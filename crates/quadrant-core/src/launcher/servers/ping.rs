//! How a server is, as the game's own list of servers asks for it. What it says
//! is from anybody and is only shown.

use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow};
use serde::Serialize;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpStream,
    time::timeout,
};

use super::{
    address::{Address, PORT},
    dns, read_icon,
};
use crate::{Result, error::ErrorCode};

const PATIENCE: Duration = Duration::from_secs(5);
/// More than an answer with the largest icon has.
const MAX_ANSWER: usize = 512 * 1024;
const MAX_VERSION: usize = 60;

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    /// How many play now, and how many can. A server can keep both to itself.
    pub players: Option<(u32, u32)>,
    /// What the server calls its version, which can be any text.
    pub version: Option<String>,
    /// How long a word to the server and back took.
    pub milliseconds: u32,
    /// A PNG.
    #[serde(skip)]
    pub icon: Option<Vec<u8>>,
}

/// Asks the server at `address`. One that is off, isn't there or is older than
/// Minecraft 1.7 fails with [`ErrorCode::ServerSilent`] after a few seconds.
pub async fn ping(address: &str) -> Result<ServerStatus> {
    let address = Address::parse(address.trim())?;
    timeout(PATIENCE, ask(&address))
        .await
        .map_err(anyhow::Error::from)
        .flatten()
        .context(ErrorCode::ServerSilent)
}

async fn ask(address: &Address) -> Result<ServerStatus> {
    let named = match address.domain() {
        Some(domain) => dns::find_server(domain).await,
        None => None,
    };
    let port = address.port.unwrap_or(PORT);
    let target = named.unwrap_or_else(|| (address.host(), port));
    let mut server = BufReader::new(TcpStream::connect(target).await?);
    let _ = server.get_ref().set_nodelay(true);

    let mut hello = vec![0];
    // No version in particular.
    write_number(&mut hello, -1);
    let host = address.host();
    write_number(&mut hello, i32::try_from(host.len())?);
    hello.extend(host.as_bytes());
    hello.extend(port.to_be_bytes());
    hello.push(1);
    send(&mut server, &hello).await?;
    let asked = Instant::now();
    send(&mut server, &[0]).await?;
    let answer = receive(&mut server, 0).await?;
    let mut milliseconds = asked.elapsed();
    let mut answer = &answer[..];
    let length = usize::try_from(read_number(&mut answer).await?)?;
    let text = answer.get(..length).context("the answer is cut short")?;
    let status: Value = serde_json::from_slice(text)?;

    // The first answer took the server some thought. Not every one gives this.
    let asked = Instant::now();
    let word = [1, 0, 0, 0, 0, 0, 0, 0, 7];
    if send(&mut server, &word).await.is_ok() && receive(&mut server, 1).await.is_ok() {
        milliseconds = asked.elapsed();
    }
    Ok(describe(
        &status,
        u32::try_from(milliseconds.as_millis()).unwrap_or(u32::MAX),
    ))
}

fn describe(status: &Value, milliseconds: u32) -> ServerStatus {
    let number = |path| {
        let number = status.pointer(path)?.as_i64()?;
        Some(u32::try_from(number.max(0)).unwrap_or(u32::MAX))
    };
    let version = status.pointer("/version/name").and_then(Value::as_str);
    let icon = status.get("favicon").and_then(Value::as_str);
    ServerStatus {
        players: number("/players/online").zip(number("/players/max")),
        version: version.map(plain).filter(|version| !version.is_empty()),
        milliseconds,
        icon: icon
            .and_then(|icon| icon.strip_prefix("data:image/png;base64,"))
            .and_then(read_icon),
    }
}

/// Text without the game's marks for colors, and not more of it than fits.
fn plain(text: &str) -> String {
    let mut plain = String::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '\u{a7}' {
            characters.next();
        } else if !character.is_control() {
            plain.push(character);
        }
    }
    plain.trim().chars().take(MAX_VERSION).collect()
}

async fn send(server: &mut BufReader<TcpStream>, contents: &[u8]) -> Result<()> {
    let mut packet = Vec::new();
    write_number(&mut packet, i32::try_from(contents.len())?);
    packet.extend(contents);
    Ok(server.write_all(&packet).await?)
}

/// What the next packet has, which has to be the one with this number.
async fn receive(server: &mut BufReader<TcpStream>, id: i32) -> Result<Vec<u8>> {
    let length = usize::try_from(read_number(server).await?)?;
    if length > MAX_ANSWER {
        return Err(anyhow!("the answer has {length} bytes"));
    }
    let mut packet = vec![0; length];
    server.read_exact(&mut packet).await?;
    let mut rest = &packet[..];
    if read_number(&mut rest).await? != id {
        return Err(anyhow!("the server answered something else"));
    }
    Ok(rest.to_vec())
}

fn write_number(out: &mut Vec<u8>, number: i32) {
    let mut number = number as u32;
    while number > 0x7f {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

async fn read_number(from: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<i32> {
    let mut number = 0;
    for place in 0..5 {
        let byte = from.read_u8().await?;
        number |= u32::from(byte & 0x7f) << (7 * place);
        if byte & 0x80 == 0 {
            return Ok(number as i32);
        }
    }
    Err(anyhow!("a number is too long"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::user_facing, launcher::png};
    use base64::{Engine as _, prelude::BASE64_STANDARD};
    use tokio::net::TcpListener;

    /// Asks a server that says `answer` to the first question, and to the second
    /// one if `is_polite`.
    async fn asked(answer: Vec<u8>, is_polite: bool) -> Result<ServerStatus> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let hello = receive(&mut socket, 0).await.unwrap();
            let mut expected = Vec::new();
            write_number(&mut expected, -1);
            expected.push(9);
            expected.extend(b"127.0.0.1");
            expected.extend(port.to_be_bytes());
            expected.push(1);
            assert_eq!(hello, expected);
            assert!(receive(&mut socket, 0).await.unwrap().is_empty());
            socket.write_all(&answer).await.unwrap();
            if is_polite {
                let word = receive(&mut socket, 1).await.unwrap();
                send(&mut socket, &[&[1], &word[..]].concat())
                    .await
                    .unwrap();
            }
        });
        ping(&format!("127.0.0.1:{port}")).await
    }

    fn packet(json: &str) -> Vec<u8> {
        let mut contents = vec![0];
        write_number(&mut contents, json.len() as i32);
        contents.extend(json.as_bytes());
        let mut packet = Vec::new();
        write_number(&mut packet, contents.len() as i32);
        packet.extend(contents);
        packet
    }

    #[tokio::test]
    async fn a_server_tells_how_it_is() {
        let icon = png::tests::header(64, 64);
        let json = serde_json::json!({
            "version": { "name": "\u{a7}aPaper\n 1.21.1", "protocol": 767 },
            "players": { "online": 12, "max": 100 },
            "description": { "text": "hi" },
            "favicon": format!("data:image/png;base64,{}", BASE64_STANDARD.encode(&icon)),
        });
        for is_polite in [true, false] {
            let status = asked(packet(&json.to_string()), is_polite).await.unwrap();
            assert_eq!(status.players, Some((12, 100)));
            assert_eq!(status.version.as_deref(), Some("Paper 1.21.1"));
            assert_eq!(status.icon.as_ref(), Some(&icon));
        }
        let status = asked(packet(r#"{"favicon": "file:///etc/passwd"}"#), true);
        let status = status.await.unwrap();
        assert_eq!(
            (status.players, status.version, status.icon),
            (None, None, None)
        );
    }

    #[tokio::test]
    async fn anything_else_is_a_server_that_does_not_answer() {
        let mut long = Vec::new();
        write_number(&mut long, MAX_ANSWER as i32 + 1);
        for answer in [
            vec![],
            b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec(),
            packet("no json"),
            vec![0xff; 6],
            // Says it has more than it has.
            vec![3, 0, 0x7f, b'{'],
            long,
        ] {
            let error = asked(answer, false).await.unwrap_err();
            assert_eq!(user_facing(error).to_string(), "errorServerSilent");
        }
        let error = ping("a b").await.unwrap_err();
        assert_eq!(user_facing(error).to_string(), "errorInvalidServerAddress");
    }

    #[tokio::test]
    async fn numbers_are_as_long_as_they_need_to_be() {
        for (number, length) in [
            (0, 1),
            (127, 1),
            (128, 2),
            (25565, 3),
            (i32::MAX, 5),
            (-1, 5),
        ] {
            let mut raw = Vec::new();
            write_number(&mut raw, number);
            assert_eq!(raw.len(), length);
            assert_eq!(read_number(&mut &raw[..]).await.unwrap(), number);
        }
    }
}
