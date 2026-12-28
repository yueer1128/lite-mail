use super::*;
use tokio::{
    io::{AsyncReadExt, copy_bidirectional},
    net::TcpStream,
};

// Never forward to an address supplied on the wire.
pub async fn tunnel(listener: &TcpListener, target: SocketAddr, http: bool, status: u16) {
    let mut socket = listener.accept().await.unwrap().0;
    let port = target.port();
    if http {
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert_eq!(line, format!("CONNECT mail.test:{port} HTTP/1.1\r\n"));
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        socket = reader.into_inner();
        socket
            .write_all(format!("HTTP/1.1 {status} Connection Established\r\n\r\n").as_bytes())
            .await
            .unwrap();
        if status != 200 {
            return;
        }
    } else {
        let mut greeting = [0; 3];
        socket.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 1, 0]);
        socket.write_all(&[5, 0]).await.unwrap();
        let mut request = [0; 14];
        socket.read_exact(&mut request).await.unwrap();
        assert_eq!(&request, b"\x05\x01\x00\x03\x09mail.test");
        assert_eq!(socket.read_u16().await.unwrap(), port);
        socket
            .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
            .await
            .unwrap();
    }
    let mut remote = TcpStream::connect(target).await.unwrap();
    let _ = copy_bidirectional(&mut socket, &mut remote).await;
}
