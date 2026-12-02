use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub at: Instant,
}
pub struct Reply {
    status: u16,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
    sent: Option<(usize, bool)>,
}
impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: vec![],
            sent: None,
        }
    }
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    pub fn cut(mut self, n: usize, hold: bool) -> Self {
        self.sent = Some((n, hold));
        self
    }
}
pub struct Server {
    pub url: String,
    log: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub fn new(handler: impl Fn(&Request, &str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        let stop = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let run = {
            let (log, stop, url) = (log.clone(), stop.clone(), url.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            let (handler, log, stop, url) =
                                (handler.clone(), log.clone(), stop.clone(), url.clone());
                            thread::spawn(move || {
                                socket.set_nonblocking(false).unwrap();
                                socket
                                    .set_read_timeout(Some(Duration::from_secs(5)))
                                    .unwrap();
                                let mut input = BufReader::new(socket);
                                let Some(req) = read_request(&mut input) else {
                                    return;
                                };
                                log.lock().unwrap().push(req.clone());
                                let reply = handler(&req, &url);
                                let socket = input.get_mut();
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 {} fixture\r\nConnection: close\r\nContent-Length: {}\r\n",
                                    reply.status,
                                    reply.body.len()
                                );
                                for (k, v) in &reply.headers {
                                    let _ = write!(socket, "{k}: {v}\r\n");
                                }
                                let _ = socket.write_all(b"\r\n");
                                let (count, hold) = reply.sent.unwrap_or((reply.body.len(), false));
                                let _ = socket.write_all(&reply.body[..count]);
                                let _ = socket.flush();
                                let until = Instant::now() + Duration::from_secs(20);
                                while hold
                                    && !stop.load(Ordering::Acquire)
                                    && Instant::now() < until
                                {
                                    thread::sleep(Duration::from_millis(20));
                                }
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(e) => panic!("{e}"),
                    }
                }
            })
        };
        Self {
            url,
            log,
            stop,
            thread: Some(run),
        }
    }
    pub fn calls(&self) -> Vec<Request> {
        self.log.lock().unwrap().clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.thread.take().unwrap().join().unwrap();
    }
}
fn read_request(input: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut first = String::new();
    input.read_line(&mut first).ok()?;
    let mut words = first.split_whitespace();
    let method = words.next()?.to_owned();
    let path = words.next()?.to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        let (k, v) = line.split_once(':')?;
        headers.insert(k.to_ascii_lowercase(), v.trim().to_string());
    }
    let size = headers
        .get("content-length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; size];
    input.read_exact(&mut body).ok()?;
    Some(Request {
        method,
        path,
        headers,
        body,
        at: Instant::now(),
    })
}
