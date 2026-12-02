use crate::{connection::Hub, credentials::Profile};
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) struct Reply {
    pub route: &'static str,
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl Reply {
    pub fn json(route: &'static str, status: u16, body: &'static str) -> Self {
        Self {
            route,
            status,
            content_type: "application/json",
            body: body.to_owned(),
        }
    }
}

pub(crate) fn serve(replies: Vec<Reply>) -> (String, JoinHandle<()>) {
    serve_observed(replies, |_| {})
}

pub(crate) fn serve_observed(
    replies: Vec<Reply>,
    observe: impl Fn(&[u8]) + Send + 'static,
) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let handle = thread::spawn(move || {
        for reply in replies {
            let until = Instant::now() + Duration::from_secs(12);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err)
                        if err.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(err) => panic!("no request for {}: {err}", reply.route),
                }
            };
            // Some platforms inherit nonblocking mode from the listener.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0; 1];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with(reply.route), "{request}");
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer test-token\r\n"));
            if let Some(length) = request.lines().find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")?
                    .trim()
                    .parse::<usize>()
                    .ok()
            }) {
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                observe(&body);
            }
            write!(stream, "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n\r\n{}", reply.status, reply.body.len(), reply.content_type, reply.body).unwrap();
        }
    });
    (url, handle)
}

pub(crate) fn hub(url: String, directory: &Path) -> Hub {
    Hub::new(&Profile::new(url, "test-token".into()), directory).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn accepts_connections_before_the_request_bytes_arrive() {
        let (url, server) = serve(vec![Reply::json("GET /test HTTP", 200, "{}")]);
        let mut client = TcpStream::connect(url.strip_prefix("http://").unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        thread::sleep(Duration::from_millis(150));
        client.write_all(
            b"GET /test HTTP/1.1\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n",
        ).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"));
        server.join().unwrap();
    }
}
