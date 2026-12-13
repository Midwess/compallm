use super::super::decode_response::read_body_chunk;
use super::{Response, validate_headers};
use embedded_io_adapters::tokio_1::FromTokio;
use reqwless::request::Method;
use std::io;
use tokio::io::{AsyncWriteExt, duplex};

#[tokio::test]
async fn response_reader_checks_body_boundaries() -> io::Result<()> {
    for (wire, valid) in [
        (
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nOK\r\n0\r\n\r\n"[..],
            true,
        ),
        (&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK"[..], true),
        (
            &b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nOK"[..],
            false,
        ),
    ] {
        let (socket, mut server) = duplex(128);
        server.write_all(wire).await?;
        server.shutdown().await?;
        let mut headers = [0; 128];
        let mut socket = FromTokio::new(socket);
        let response = Response::read(&mut socket, Method::POST, &mut headers)
            .await
            .map_err(io::Error::other)?;
        assert!(validate_headers(&response).is_ok());
        let mut body = response.body().reader();
        let mut buffer = [0; 16];
        assert!(matches!(
            read_body_chunk(&mut body, &mut buffer).await,
            Ok(2)
        ));
        assert_eq!(&buffer[..2], b"OK");
        assert_eq!(
            matches!(read_body_chunk(&mut body, &mut buffer).await, Ok(0)),
            valid
        );
    }
    Ok(())
}
