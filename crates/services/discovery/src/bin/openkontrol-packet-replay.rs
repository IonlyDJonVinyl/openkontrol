use std::io::{self, BufRead, BufReader, Read};

fn hex_bytes(value: &str) -> Option<Vec<u8>> {
    let value = value.replace(':', "");
    if !value.is_ascii() || value.len() % 2 != 0 || value.len() > 131_070 {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).ok())
        .collect()
}

fn main() -> anyhow::Result<()> {
    if let Some(path) = std::env::args_os().nth(1) {
        let file = std::fs::File::open(path)?;
        return replay_pcap(BufReader::new(file), |row| println!("{row}"));
    }
    for line in io::stdin().lock().lines() {
        let line = line?;
        let fields: Vec<_> = line.split('\t').collect();
        let [timestamp, source, port, payload] = fields.as_slice() else {
            continue;
        };
        let (Ok(sender), Ok(port), Some(bytes)) =
            (source.parse(), port.parse(), hex_bytes(payload))
        else {
            continue;
        };
        let decoded = openkontrol_discovery::inspect_datagram(port, sender, &bytes);
        println!(
            "{}",
            serde_json::json!({ "timestamp": timestamp, "source": source, "port": port, "decoded": decoded })
        );
    }
    Ok(())
}

fn replay_pcap(mut file: impl Read, mut emit: impl FnMut(serde_json::Value)) -> anyhow::Result<()> {
    let mut header = [0; 24];
    file.read_exact(&mut header)?;
    let (little, nanos) = match header[..4] {
        [0xd4, 0xc3, 0xb2, 0xa1] => (true, false),
        [0xa1, 0xb2, 0xc3, 0xd4] => (false, false),
        [0x4d, 0x3c, 0xb2, 0xa1] => (true, true),
        [0xa1, 0xb2, 0x3c, 0x4d] => (false, true),
        _ => anyhow::bail!("Expected classic PCAP. Use the TShark bridge for PCAPNG."),
    };
    let read_word = |bytes: &[u8]| {
        let word = bytes.try_into().unwrap();
        if little {
            u32::from_le_bytes(word)
        } else {
            u32::from_be_bytes(word)
        }
    };
    anyhow::ensure!(
        read_word(&header[20..24]) & 0xffff == 1,
        "Only Ethernet captures are supported"
    );
    let mut record = [0; 16];
    loop {
        if file.read(&mut record[..1])? == 0 {
            break;
        }
        file.read_exact(&mut record[1..])?;
        let length = read_word(&record[8..12]) as usize;
        anyhow::ensure!(length <= 262_144, "Oversized PCAP record");
        let mut frame = vec![0; length];
        file.read_exact(&mut frame)?;
        if let Some((source, port, payload)) = ethernet_udp(&frame) {
            if !matches!(port, 50000..=50002 | 50004..=50005) {
                continue;
            }
            let fraction = read_word(&record[4..8]);
            let digits = if nanos { 9 } else { 6 };
            let timestamp = format!("{}.{fraction:0digits$}", read_word(&record[..4]));
            emit(serde_json::json!({
                "timestamp": timestamp, "source": source, "port": port,
                "decoded": openkontrol_discovery::inspect_datagram(port, source.into(), payload)
            }));
        }
    }
    Ok(())
}

fn ethernet_udp(frame: &[u8]) -> Option<(std::net::Ipv4Addr, u16, &[u8])> {
    let mut offset = 14;
    let mut kind = u16::from_be_bytes(frame.get(12..14)?.try_into().ok()?);
    while matches!(kind, 0x8100 | 0x88a8) {
        kind = u16::from_be_bytes(frame.get(offset + 2..offset + 4)?.try_into().ok()?);
        offset += 4;
    }
    if kind != 0x0800 {
        return None;
    }
    let ip = frame.get(offset..)?;
    let header = ip.get(..20)?;
    let size = usize::from(u16::from_be_bytes([header[2], header[3]]));
    let ihl = usize::from(header[0] & 15) * 4;
    if header[0] >> 4 != 4
        || ihl < 20
        || header[9] != 17
        || u16::from_be_bytes([header[6], header[7]]) & 0x3fff != 0
    {
        return None;
    }
    let udp = ip.get(ihl..size)?;
    let header_udp = udp.get(..8)?;
    let size = usize::from(u16::from_be_bytes([header_udp[4], header_udp[5]]));
    let port = u16::from_be_bytes([header_udp[2], header_udp[3]]);
    Some((
        std::net::Ipv4Addr::new(header[12], header[13], header[14], header[15]),
        port,
        udp.get(8..size)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_pcap_replays_native_position_without_network_io() {
        let mut frame = vec![0; 14 + 20 + 8 + 60];
        frame[12..14].copy_from_slice(&[8, 0]);
        frame[14] = 0x45;
        frame[16..18].copy_from_slice(&88_u16.to_be_bytes());
        frame[23] = 17;
        frame[26..30].copy_from_slice(&[192, 0, 2, 5]);
        frame[36..38].copy_from_slice(&50001_u16.to_be_bytes());
        frame[38..40].copy_from_slice(&68_u16.to_be_bytes());
        let payload = &mut frame[42..];
        payload[..10].copy_from_slice(b"Qspt1WmJOL");
        payload[10] = 0x0b;
        payload[0x21] = 2;
        payload[0x28..0x2c].copy_from_slice(&3333_i32.to_be_bytes());
        let mut pcap = vec![0; 24];
        pcap[..4].copy_from_slice(&[0xd4, 0xc3, 0xb2, 0xa1]);
        pcap[20] = 1;
        let length = frame.len() as u32;
        for value in [1_u32, 42, length, length] {
            pcap.extend(value.to_le_bytes());
        }
        pcap.extend(frame);
        let mut results = Vec::new();
        replay_pcap(pcap.as_slice(), |row| results.push(row)).unwrap();
        assert_eq!(
            results[0]["decoded"],
            serde_json::json!({"deck": 2, "seconds": 3.333})
        );
        assert!(replay_pcap(&pcap[..pcap.len() - 1], |_| {}).is_err());
    }

    #[test]
    fn decode_tshark_payload() {
        assert_eq!(hex_bytes("51:73:00"), Some(vec![81, 115, 0]));
        assert!(hex_bytes("abc").is_none());
        assert!(hex_bytes("💿").is_none());
    }
}
