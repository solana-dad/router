//! HTTP/1.1, as much as a JSON-RPC call needs, on both sides: a head of
//! lines and a body framed by its length or in chunks.

use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

/// The most a head may take.
pub const HEAD_MOST: usize = 64 << 10;
/// The most a body may take.
pub const BODY_MOST: usize = 256 << 20;

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

/// A message's first line and its headers, names in lower case; `None`
/// where the stream ended before a byte of it.
pub async fn read_head<R: AsyncBufRead + Unpin>(
    r: &mut R,
) -> io::Result<Option<(String, Vec<(String, String)>)>> {
    let mut first = String::new();
    if r.read_line(&mut first).await? == 0 {
        return Ok(None);
    }
    let mut taken = first.len();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).await? == 0 {
            return Err(invalid("the head ends before its blank line"));
        }
        taken += line.len();
        if taken > HEAD_MOST {
            return Err(invalid("a head past 64 KiB"));
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| invalid("a header with no colon"))?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    Ok(Some((
        first.trim_end_matches(['\r', '\n']).to_string(),
        headers,
    )))
}

/// The value of the header `name`, in lower case.
pub fn header<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// A body: in chunks, of its length, or, where `to_end` and neither is
/// said, to the stream's end; where none of these, empty.
pub async fn read_body<R: AsyncBufRead + Unpin>(
    r: &mut R,
    headers: &[(String, String)],
    to_end: bool,
) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    if header(headers, "transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut line = String::new();
            r.read_line(&mut line).await?;
            let size = line.trim().split(';').next().unwrap_or("");
            let size = usize::from_str_radix(size, 16).map_err(|_| invalid("a chunk's size"))?;
            if size == 0 {
                // The trailers, to their blank line.
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).await? == 0 || line.trim().is_empty() {
                        return Ok(body);
                    }
                }
            }
            // `body` is never past the most, and a size any number.
            if size > BODY_MOST - body.len() {
                return Err(invalid("a body past 256 MiB"));
            }
            let at = body.len();
            body.resize(at + size, 0);
            r.read_exact(&mut body[at..]).await?;
            let mut end = [0; 2];
            r.read_exact(&mut end).await?;
        }
    }
    if let Some(len) = header(headers, "content-length") {
        let len: usize = len.parse().map_err(|_| invalid("a length"))?;
        if len > BODY_MOST {
            return Err(invalid("a body past 256 MiB"));
        }
        body.resize(len, 0);
        r.read_exact(&mut body).await?;
    } else if to_end {
        r.take(BODY_MOST as u64 + 1).read_to_end(&mut body).await?;
        if body.len() > BODY_MOST {
            return Err(invalid("a body past 256 MiB"));
        }
    }
    Ok(body)
}

/// The words of a status a double answers with.
pub fn reason(status: u32) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}
