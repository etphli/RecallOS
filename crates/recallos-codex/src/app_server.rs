use std::{
    collections::{HashSet, VecDeque},
    process::Stdio,
};

use serde::Serialize;
use serde_json::{Value, json, value::RawValue};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

use crate::{ChatOptions, ChatSpeed, CodexError, CodexEvent, message_stream::MessageStream};

impl ChatSpeed {
    pub(crate) fn service_tier(self) -> &'static str {
        match self {
            Self::Standard => "default",
            Self::Fast => "priority",
        }
    }
}

const MAX_FRAME_BYTES: u64 = 1024 * 1024;
const MAX_TURN_BYTES: usize = 512 * 1024;

pub(crate) struct AppServer {
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    queued: VecDeque<Value>,
    next_id: u32,
}

impl AppServer {
    pub(crate) async fn start(mut command: Command) -> Result<Self, CodexError> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().ok_or(CodexError::Failed)?;
        let output = BufReader::new(child.stdout.take().ok_or(CodexError::Failed)?);
        let mut server = Self {
            _child: child,
            input,
            output,
            queued: VecDeque::new(),
            next_id: 0,
        };
        server.call("initialize", json!({
            "clientInfo": { "name": "recallos", "title": "RecallOS", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": { "experimentalApi": true },
        })).await?;
        server
            .send(json!({ "method": "initialized", "params": {} }))
            .await?;
        Ok(server)
    }

    pub(crate) async fn start_turn(
        &mut self,
        model: &str,
        provider: &str,
        instructions: &str,
        input: &str,
        schema: &RawValue,
        options: Option<&ChatOptions>,
    ) -> Result<(String, String), CodexError> {
        let thread = self
            .call(
                "thread/start",
                json!({
                    "model": model,
                    "modelProvider": provider,
                    "allowProviderModelFallback": false,
                    "ephemeral": true,
                    "approvalPolicy": "never",
                    "sandbox": "read-only",
                    "environments": [],
                    "dynamicTools": [],
                    "baseInstructions": instructions,
                    "developerInstructions": instructions,
                    "experimentalRawEvents": false,
                }),
            )
            .await?;
        let thread_id = thread["thread"]["id"]
            .as_str()
            .ok_or(CodexError::Failed)?
            .to_owned();
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct TurnParams<'a> {
            thread_id: &'a str,
            input: Value,
            output_schema: &'a RawValue,
            summary: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            service_tier_for_turn: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            effort: Option<&'a str>,
        }
        let params = TurnParams {
            thread_id: &thread_id,
            input: json!([{ "type": "text", "text": input }]),
            output_schema: schema,
            summary: if options.is_some() {
                "detailed"
            } else {
                "auto"
            },
            service_tier_for_turn: options.map(|options| options.speed.service_tier()),
            effort: options.and_then(|options| options.effort.as_deref()),
        };
        let result = self.call("turn/start", params).await?;
        let turn_id = result["turn"]["id"]
            .as_str()
            .ok_or(CodexError::Failed)?
            .to_owned();
        Ok((thread_id, turn_id))
    }

    pub(crate) async fn collect(
        &mut self,
        thread: &str,
        turn: &str,
        emit: &mut (impl FnMut(CodexEvent) + Send),
    ) -> Result<(String, String), CodexError> {
        let mut message_stream = MessageStream::default();
        let mut streamed_item = None;
        let mut emitted = String::new();
        let mut answer = None;
        let mut streamed_summaries = HashSet::new();
        let mut bytes = 0;
        loop {
            let event = match self.queued.pop_front() {
                Some(event) => event,
                None => self.receive().await?,
            };
            let params = &event["params"];
            if params["threadId"] != thread {
                continue;
            }
            let method = event["method"].as_str().unwrap_or_default();
            if method == "turn/completed" && params["turn"]["id"] == turn {
                if params["turn"]["status"] != "completed" {
                    return Err(CodexError::Failed);
                }
                return answer
                    .map(|answer| (answer, emitted))
                    .ok_or(CodexError::InvalidProposal);
            }
            if params["turnId"] != turn {
                continue;
            }
            match method {
                "item/reasoning/summaryTextDelta" => {
                    if let Some(delta) = params["delta"].as_str().filter(|text| !text.is_empty()) {
                        count_bytes(&mut bytes, delta)?;
                        if let Some(id) = params["itemId"].as_str() {
                            streamed_summaries.insert(id.to_owned());
                        }
                        emit(CodexEvent::ReasoningSummaryDelta(delta.to_owned()));
                    }
                }
                "item/agentMessage/delta" => {
                    let item = params["itemId"].as_str().ok_or(CodexError::Failed)?;
                    let delta = params["delta"].as_str().ok_or(CodexError::Failed)?;
                    count_bytes(&mut bytes, delta)?;
                    if streamed_item.as_deref() != Some(item) && emitted.is_empty() {
                        streamed_item = Some(item.to_owned());
                        message_stream = MessageStream::default();
                    }
                    if streamed_item.as_deref() == Some(item) {
                        let delta = message_stream.feed(delta)?;
                        if !delta.is_empty() {
                            emitted.push_str(&delta);
                            emit(CodexEvent::AnswerDelta(delta));
                        }
                    }
                }
                "item/completed" => {
                    let item = &params["item"];
                    if item["type"] == "reasoning"
                        && item["id"]
                            .as_str()
                            .is_some_and(|id| !streamed_summaries.contains(id))
                    {
                        if let Some(summary) = item["summary"].as_array() {
                            for part in summary
                                .iter()
                                .filter_map(Value::as_str)
                                .filter(|s| !s.is_empty())
                            {
                                count_bytes(&mut bytes, part)?;
                                emit(CodexEvent::ReasoningSummaryDelta(format!("\n\n{part}")));
                            }
                        }
                    }
                    if item["type"] == "agentMessage"
                        && item["phase"] != "commentary"
                        && item["phase"] != "partial_answer"
                    {
                        let text = item["text"].as_str().ok_or(CodexError::Failed)?;
                        count_bytes(&mut bytes, text)?;
                        answer = Some(text.to_owned());
                    }
                }
                _ => {}
            }
        }
    }

    async fn call(&mut self, method: &str, params: impl Serialize) -> Result<Value, CodexError> {
        #[derive(Serialize)]
        struct Request<'a, P> {
            id: u32,
            method: &'a str,
            params: P,
        }
        self.next_id += 1;
        let id = self.next_id;
        self.send(Request { id, method, params }).await?;
        loop {
            let frame = self.receive().await?;
            if frame["id"] == id {
                return frame.get("result").cloned().ok_or(CodexError::Failed);
            }
            if matches!(
                frame["method"].as_str(),
                Some(
                    "item/agentMessage/delta"
                        | "item/reasoning/summaryTextDelta"
                        | "turn/completed"
                )
            ) || (frame["method"] == "item/completed"
                && frame["params"]["item"]["type"] == "agentMessage")
            {
                if self.queued.len() >= 64 {
                    return Err(CodexError::Failed);
                }
                self.queued.push_back(frame);
            }
        }
    }

    async fn send(&mut self, frame: impl Serialize) -> Result<(), CodexError> {
        let mut bytes = serde_json::to_vec(&frame).map_err(|_| CodexError::Failed)?;
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn receive(&mut self) -> Result<Value, CodexError> {
        let mut line = Vec::new();
        let count = (&mut self.output)
            .take(MAX_FRAME_BYTES + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 || count as u64 > MAX_FRAME_BYTES {
            return Err(CodexError::Failed);
        }
        let frame: Value = serde_json::from_slice(&line).map_err(|_| CodexError::Failed)?;
        if frame.get("id").is_some() && frame.get("method").is_some() {
            // Any server request would require host capabilities beyond proposing edits.
            return Err(CodexError::Isolation);
        }
        Ok(frame)
    }
}

fn count_bytes(total: &mut usize, text: &str) -> Result<(), CodexError> {
    *total += text.len();
    if *total > MAX_TURN_BYTES {
        return Err(CodexError::InvalidProposal);
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn streams_answer_and_public_summary_without_forwarding_raw_reasoning() {
        let workspace = tempfile::tempdir().unwrap();
        let ack = workspace.path().join("acknowledged");
        let mut command = Command::new("/bin/sh");
        command.kill_on_drop(true).arg("-c").arg(r#"
read -r initialize
printf '%s\n' '{"id":1,"result":{}}'
read -r initialized
read -r thread
printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread-1"}}}'
read -r turn
case "$turn" in
  *'"outputSchema":{"properties":{"op":{},"confidence":{}}}'*) ;;
  *) exit 1 ;;
esac
case "$turn" in
  *'"summary":"detailed"'*'"effort":"high"'*) ;;
  *) exit 1 ;;
esac
printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn-1"}}}'
printf '%s\n' '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"live-summary","delta":"Checking the note."}}'
printf '%s\n' '{"method":"item/reasoning/textDelta","params":{"threadId":"thread-1","turnId":"turn-1","delta":"PRIVATE"}}'
printf '%s\n' '{"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"answer","delta":"{\"message\": \"Hello"}}'
while [ ! -e "$1" ]; do sleep 0.01; done
printf '%s\n' '{"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"answer","delta":" there!\",\"operations\":[],\"replacement_text\":null}"}}'
printf '%s\n' '{"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{"id":"live-summary","type":"reasoning","summary":["Checking the note."],"content":["PRIVATE"]}}}'
printf '%s\n' '{"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{"id":"completed-summary","type":"reasoning","summary":["Found matching evidence."],"content":["PRIVATE"]}}}'
printf '%s\n' '{"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{"type":"agentMessage","phase":"final_answer","text":"{\"message\": \"Hello there!\",\"operations\":[],\"replacement_text\":null}"}}}'
printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}}'
"#).arg("fixture").arg(&ack);
        let mut server = AppServer::start(command).await.unwrap();
        let (thread, turn) = server
            .start_turn(
                "test-model",
                "fixture",
                "Say hello",
                "Fixture",
                serde_json::from_str(r#"{"properties":{"op":{},"confidence":{}}}"#).unwrap(),
                Some(&ChatOptions {
                    effort: Some("high".into()),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        let (send, mut recv) = tokio::sync::mpsc::unbounded_channel();
        // The child withholds the final answer until this test sees an actual delta.
        let mut emit = |event| send.send(event).unwrap();
        let collect = server.collect(&thread, &turn, &mut emit);
        let make_progress = async {
            assert_eq!(
                recv.recv().await,
                Some(CodexEvent::ReasoningSummaryDelta(
                    "Checking the note.".into()
                ))
            );
            assert_eq!(
                recv.recv().await,
                Some(CodexEvent::AnswerDelta("Hello".into()))
            );
            tokio::fs::write(&ack, []).await.unwrap();
            assert_eq!(
                recv.recv().await,
                Some(CodexEvent::AnswerDelta(" there!".into()))
            );
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(collect, make_progress)
        })
        .await
        .unwrap();
        let (raw, text) = result.unwrap();
        assert_eq!(text, "Hello there!");
        assert_eq!(
            serde_json::from_str::<Value>(&raw).unwrap()["message"],
            text
        );
        assert_eq!(
            recv.try_recv().unwrap(),
            CodexEvent::ReasoningSummaryDelta("\n\nFound matching evidence.".into())
        );
        assert!(recv.try_recv().is_err());
    }
}
