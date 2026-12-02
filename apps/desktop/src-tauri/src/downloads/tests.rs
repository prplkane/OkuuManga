use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Cursor, Write},
    net::TcpListener,
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[test]
fn reopening_the_desktop_worker_resumes_the_saved_bytes_without_a_ui_command() {
    const CUT: usize = 96 * 1024;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("page.gif", stored).unwrap();
    zip.write_all(b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;").unwrap();
    zip.start_file("notes.txt", stored).unwrap();
    zip.write_all(&vec![b'x'; 160 * 1024]).unwrap();
    let book = zip.finish().unwrap().into_inner();
    let expected = book.clone();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/chapter.cbz", listener.local_addr().unwrap());
    let (sent, requests) = mpsc::channel();
    let server = thread::spawn(move || {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let headers = BufReader::new(&socket)
                .lines()
                .map(|line| line.unwrap().to_ascii_lowercase())
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            if attempt == 0 {
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n",
                    book.len()
                )
                .unwrap();
            } else {
                write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {CUT}-{}/{}\r\n",
                    book.len() - CUT, book.len() - 1, book.len()).unwrap();
            }
            socket
                .write_all(b"ETag: \"book-v1\"\r\nConnection: close\r\n\r\n")
                .unwrap();
            let body = if attempt == 0 {
                &book[..CUT]
            } else {
                &book[CUT..]
            };
            socket.write_all(body).unwrap();
            drop(socket);
            sent.send(headers).unwrap();
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let reader = Queue::open(&path).unwrap();
    let job = reader.enqueue(Source::Archive { url }, None).unwrap();
    let (import, imports) = mpsc::channel::<String>();
    let launch = || {
        let path = path.clone();
        let import = import.clone();
        let (keep_alive, receiver) = mpsc::sync_channel(1);
        let handle = thread::spawn(move || {
            work(path, receiver, Arc::new(Mutex::new(None)), |id| {
                import.send(id.to_owned()).unwrap()
            });
        });
        (keep_alive, handle)
    };

    let (first, worker) = launch();
    let headers = requests.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!headers.iter().any(|line| line.starts_with("range:")));
    // A queued notification during a transfer must not spin-retry an interrupted request.
    first.send(()).unwrap();
    drop(first);
    worker.join().unwrap();
    let saved = reader.list().unwrap().pop().unwrap();
    assert_eq!(saved.state, "interrupted");
    assert_eq!(saved.saved_bytes, CUT as u64);
    assert!(imports.try_recv().is_err());

    let (second, worker) = launch();
    let headers = requests.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(headers.contains(&format!("range: bytes={CUT}-")));
    assert!(headers.contains(&"if-range: \"book-v1\"".to_owned()));
    assert_eq!(
        imports.recv_timeout(Duration::from_secs(10)).unwrap(),
        job.id
    );
    drop(second);
    worker.join().unwrap();
    server.join().unwrap();
    let done = reader.list().unwrap().pop().unwrap();
    assert_eq!(done.state, "complete");
    assert_eq!(fs::read(done.output_path.unwrap()).unwrap(), expected);
}
