use crate::Hub;
use recallos_codex::CancellationToken;
use std::time::Duration;

impl Hub {
    pub async fn run_auto_link_worker(&self, client_id: String, cancellation: CancellationToken) {
        let mut cursor = 0;
        let mut scanned = 0;
        let mut linked = 0;
        loop {
            if cancellation.is_cancelled() {
                return;
            }
            let worker_id = client_id.clone();
            let delay = match self
                .run(move |store| Ok(store.auto_link_page(&worker_id, cursor)?))
                .await
            {
                Ok(page) => {
                    scanned += page.scanned;
                    linked += page.batches.len();
                    if !page.batches.is_empty() {
                        eprintln!(
                            "recallos-hub: automatic link batches {}",
                            page.batches.join(", ")
                        );
                    }
                    if let Some(next) = page.next {
                        cursor = next;
                        Duration::from_secs(1)
                    } else {
                        eprintln!("recallos-hub: automatic links scanned {scanned} nodes, added {linked} links");
                        cursor = 0;
                        scanned = 0;
                        linked = 0;
                        Duration::from_secs(300)
                    }
                }
                Err(error) => {
                    eprintln!(
                        "recallos-hub: automatic link scan could not proceed ({})",
                        error.code
                    );
                    Duration::from_secs(60)
                }
            };
            tokio::select! {
                _ = cancellation.cancelled() => return,
                _ = tokio::time::sleep(delay) => {},
            }
        }
    }
}
