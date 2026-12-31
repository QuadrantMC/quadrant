//! The records that say where the server of a domain really is. The system's
//! own functions for names don't know them.

/// Where the Minecraft server of `domain` is, if the domain says so.
pub async fn find_server(domain: &str) -> Option<(String, u16)> {
    let name = format!("_minecraft._tcp.{}", domain.trim_end_matches('.'));
    system::ask(name).await
}

#[cfg(unix)]
mod system {
    use std::{
        net::{IpAddr, SocketAddr},
        time::Duration,
    };
    use tokio::{net::UdpSocket, time::timeout};

    const SERVICE: u16 = 33;
    const PATIENCE: Duration = Duration::from_millis(1200);

    pub async fn ask(name: String) -> Option<(String, u16)> {
        let config = tokio::fs::read_to_string("/etc/resolv.conf").await.ok()?;
        for server in name_servers(&config).into_iter().take(3) {
            match timeout(PATIENCE, ask_one(SocketAddr::new(server, 53), &name)).await {
                Ok(Ok(answer)) => return answer,
                Ok(Err(error)) => log::warn!("{server} didn't tell where {name} is: {error}"),
                Err(_) => log::warn!("{server} didn't tell where {name} is in time"),
            }
        }
        None
    }

    pub fn name_servers(config: &str) -> Vec<IpAddr> {
        let lines = config.lines().map(str::split_whitespace);
        lines
            .filter_map(|mut words| {
                (words.next() == Some("nameserver"))
                    .then(|| words.next()?.parse().ok())
                    .flatten()
            })
            .collect()
    }

    pub async fn ask_one(server: SocketAddr, name: &str) -> std::io::Result<Option<(String, u16)>> {
        let own: SocketAddr = match server {
            SocketAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
            SocketAddr::V6(_) => ([0_u16; 8], 0).into(),
        };
        // Connected, so that nobody else can answer.
        let socket = UdpSocket::bind(own).await?;
        socket.connect(server).await?;
        let mut id = [0; 2];
        getrandom::fill(&mut id).map_err(std::io::Error::other)?;
        let Some(question) = question(id, name) else {
            return Ok(None);
        };
        socket.send(&question).await?;
        let mut answer = [0; 4096];
        loop {
            let length = socket.recv(&mut answer).await?;
            if let Some(answer) = answer[..length].strip_prefix(&id) {
                return Ok(best(&[&id, answer].concat(), &question));
            }
        }
    }

    fn question(id: [u8; 2], name: &str) -> Option<Vec<u8>> {
        // One question, and please ask others for the answer.
        let mut raw = [&id[..], &[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]].concat();
        for label in name.split('.') {
            let length = u8::try_from(label.len()).ok()?;
            if !(1..=63).contains(&length) {
                return None;
            }
            raw.push(length);
            raw.extend(label.as_bytes());
        }
        raw.push(0);
        raw.extend(SERVICE.to_be_bytes());
        raw.extend(1_u16.to_be_bytes());
        Some(raw)
    }

    /// The answer to prefer: the lowest priority, then the greatest weight.
    pub fn best(raw: &[u8], question: &[u8]) -> Option<(String, u16)> {
        let is_answer = raw.get(2)? & 0x80 != 0;
        // The question comes back in front of the answers, in any letter case.
        let asked = raw.get(12..question.len())?;
        if !is_answer || !asked.eq_ignore_ascii_case(&question[12..]) {
            return None;
        }
        let number = |at: usize| Some(u16::from_be_bytes(raw.get(at..at + 2)?.try_into().ok()?));
        let mut at = question.len();
        let mut found = Vec::new();
        for _ in 0..number(6)? {
            at = name_at(raw, at)?.1;
            let (kind, length) = (number(at)?, number(at + 8)?);
            at += 10;
            if kind == SERVICE {
                let (host, _) = name_at(raw, at + 6)?;
                let order = (number(at)?, std::cmp::Reverse(number(at + 2)?));
                found.push((order, host, number(at + 4)?));
            }
            at += usize::from(length);
        }
        let (_, host, port) = found.into_iter().min_by_key(|(order, ..)| *order)?;
        // A single dot says that there is no such service.
        (!host.is_empty() && port != 0).then_some((host, port))
    }

    /// The name at `at`, and where what follows it starts. A name can go on
    /// somewhere earlier.
    fn name_at(raw: &[u8], mut at: usize) -> Option<(String, usize)> {
        let mut labels: Vec<String> = Vec::new();
        let mut end = None;
        for _ in 0..128 {
            let length = usize::from(*raw.get(at)?);
            match length {
                0 => return Some((labels.join("."), end.unwrap_or(at + 1))),
                1..=63 => {
                    let label = std::str::from_utf8(raw.get(at + 1..at + 1 + length)?).ok()?;
                    labels.push(label.to_string());
                    at += 1 + length;
                }
                0xc0.. => {
                    end.get_or_insert(at + 2);
                    at = (length & 0x3f) << 8 | usize::from(*raw.get(at + 1)?);
                }
                _ => return None,
            }
        }
        None
    }
}

#[cfg(target_os = "windows")]
mod system {
    use windows_sys::Win32::NetworkManagement::Dns::{
        DNS_QUERY_STANDARD, DNS_RECORDW, DNS_TYPE_SRV, DnsFree, DnsFreeRecordList, DnsQuery_W,
    };

    pub async fn ask(name: String) -> Option<(String, u16)> {
        let asked = tokio::task::spawn_blocking(move || ask_windows(&name));
        asked.await.ok()?
    }

    fn ask_windows(name: &str) -> Option<(String, u16)> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut records: *mut DNS_RECORDW = std::ptr::null_mut();
        // SAFETY: `name` ends with a zero, and what isn't given may be null.
        let failed = unsafe {
            DnsQuery_W(
                name.as_ptr(),
                DNS_TYPE_SRV,
                DNS_QUERY_STANDARD,
                std::ptr::null_mut(),
                (&raw mut records).cast(),
                std::ptr::null_mut(),
            )
        };
        if failed != 0 {
            return None;
        }
        let mut found = Vec::new();
        let mut next = records;
        // SAFETY: Windows gave a list that ends with a null, and each record with
        // the type SRV has that data with a name that ends with a zero.
        unsafe {
            while let Some(record) = next.as_ref() {
                if record.wType == DNS_TYPE_SRV {
                    let data = record.Data.SRV;
                    let length = (0..256).find(|at| *data.pNameTarget.add(*at) == 0);
                    let target =
                        std::slice::from_raw_parts(data.pNameTarget, length.unwrap_or_default());
                    found.push((
                        (data.wPriority, std::cmp::Reverse(data.wWeight)),
                        String::from_utf16_lossy(target),
                        data.wPort,
                    ));
                }
                next = record.pNext;
            }
            DnsFree(records.cast(), DnsFreeRecordList);
        }
        let (_, host, port) = found.into_iter().min_by_key(|(order, ..)| *order)?;
        (!host.is_empty() && port != 0).then_some((host, port))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::system::*;
    use tokio::net::UdpSocket;

    const NAME: &str = "_minecraft._tcp.a.example";

    /// Answers one question with these records, given as priority, weight, port
    /// and the raw name.
    async fn answer(records: Vec<(u16, u16, u16, Vec<u8>)>) -> Option<(String, u16)> {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let serve = async move {
            let mut raw = [0; 512];
            let (length, from) = server.recv_from(&mut raw).await.unwrap();
            let mut reply = raw[..length].to_vec();
            reply[2] = 0x81;
            reply[7] = records.len() as u8 + 1;
            // An alias, which isn't what was asked for.
            reply.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 2, 0xc0, 12]);
            for (priority, weight, port, host) in records {
                reply.extend([0xc0, 12, 0, 33, 0, 1, 0, 0, 0, 9]);
                reply.extend((host.len() as u16 + 6).to_be_bytes());
                for number in [priority, weight, port] {
                    reply.extend(number.to_be_bytes());
                }
                reply.extend(host);
            }
            // Somebody who guesses is not listened to.
            let mut wrong = reply.clone();
            wrong[0] ^= 1;
            server.send_to(&wrong, from).await.unwrap();
            server.send_to(&reply, from).await.unwrap();
        };
        let (found, ()) = tokio::join!(ask_one(address, NAME), serve);
        found.unwrap()
    }

    #[tokio::test]
    async fn the_preferred_server_of_a_domain_is_found() {
        // `mc` and then what the question has from its third label on.
        let mc = || vec![2, b'm', b'c', 0xc0, 12 + 11 + 5];
        let records = vec![(5, 9, 1, mc()), (1, 1, 2, mc()), (1, 7, 25570, mc())];
        let found = answer(records).await;
        assert_eq!(found, Some(("mc.a.example".to_string(), 25570)));
        assert_eq!(answer(vec![(0, 0, 1, vec![0])]).await, None);
        assert_eq!(answer(vec![]).await, None);
        // A name that leads to itself.
        assert_eq!(
            answer(vec![(0, 0, 1, vec![0xc0, 12, 0])])
                .await
                .map(|it| it.1),
            Some(1)
        );
        let itself = 12 + NAME.len() as u8 + 2 + 4 + 14 + 12 + 6;
        assert_eq!(answer(vec![(0, 0, 1, vec![0xc0, itself])]).await, None);
    }

    #[test]
    fn the_system_names_who_to_ask() {
        let config =
            "# made by hand\nnameserver 10.0.0.1\nsearch lan\n nameserver ::1 \nnameserver x\n";
        let servers = name_servers(config);
        assert_eq!(servers.len(), 2);
        assert!(servers[1].is_ipv6());
        for length in 0..40 {
            assert_eq!(best(&vec![0xff; length], &[0; 20]), None);
        }
    }
}
