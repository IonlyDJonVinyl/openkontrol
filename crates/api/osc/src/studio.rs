use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};

use openkontrol_types::graph::{osc_integer, Signal};
use rosc::{OscMessage, OscPacket, OscType};

pub fn bind_input(address: SocketAddrV4) -> std::io::Result<UdpSocket> {
    if address.ip().is_unspecified() || address.ip().is_multicast() || address.ip().is_broadcast() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OSC input requires a specific local address",
        ));
    }
    let socket = UdpSocket::bind(address)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

pub fn bind_output() -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

pub enum GraphDatagram {
    Empty,
    Ignored,
    Message {
        source: Ipv4Addr,
        path: String,
        signal: Signal,
    },
}

/// Graph inputs deliberately accept only a single immediate, scalar message.
pub fn receive(socket: &UdpSocket) -> std::io::Result<GraphDatagram> {
    let mut buffer = [0; 4096];
    let (length, source) = match socket.recv_from(&mut buffer) {
        Ok(packet) => packet,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            return Ok(GraphDatagram::Empty);
        }
        Err(error) => return Err(error),
    };
    let SocketAddr::V4(source) = source else {
        return Ok(GraphDatagram::Ignored);
    };
    if length == buffer.len() {
        return Ok(GraphDatagram::Ignored);
    }
    let Ok(OscPacket::Message(message)) = rosc::decoder::decode(&buffer[..length]) else {
        return Ok(GraphDatagram::Ignored);
    };
    let signal = match &message.args[..] {
        [] => Signal::Trigger,
        [OscType::Bool(value)] => Signal::Bool(*value),
        [OscType::String(value)] if value.len() <= 1024 && !value.contains('\0') => {
            Signal::Text(value.clone())
        }
        [OscType::Int(value)] => Signal::Number(f64::from(*value)),
        [OscType::Double(value)] if value.is_finite() => Signal::Number(*value),
        [OscType::Float(value)] if value.is_finite() => Signal::Number(f64::from(*value)),
        _ => return Ok(GraphDatagram::Ignored),
    };
    Ok(GraphDatagram::Message {
        source: *source.ip(),
        path: message.addr,
        signal,
    })
}

pub fn transmit(
    socket: &UdpSocket,
    target: SocketAddrV4,
    path: &str,
    signal: &Signal,
) -> anyhow::Result<()> {
    let args = match signal {
        Signal::Number(value) if value.is_finite() => vec![OscType::Double(*value)],
        Signal::Bool(value) => vec![OscType::Bool(*value)],
        Signal::Text(value) if value.len() <= 1024 && !value.contains('\0') => {
            vec![OscType::String(value.clone())]
        }
        Signal::Trigger => Vec::new(),
        _ => anyhow::bail!("Unsupported OSC graph value"),
    };
    transmit_args(socket, target, path, args)
}

pub fn transmit_integer(
    socket: &UdpSocket,
    target: SocketAddrV4,
    path: &str,
    signal: &Signal,
) -> anyhow::Result<()> {
    let value = osc_integer(signal)
        .ok_or_else(|| anyhow::anyhow!("Expected a signed 32-bit OSC integer"))?;
    transmit_args(socket, target, path, vec![OscType::Int(value)])
}

fn transmit_args(
    socket: &UdpSocket,
    target: SocketAddrV4,
    path: &str,
    args: Vec<OscType>,
) -> anyhow::Result<()> {
    let packet = OscPacket::Message(OscMessage {
        addr: path.into(),
        args,
    });
    let bytes = rosc::encoder::encode(&packet).map_err(|error| anyhow::anyhow!("{error:?}"))?;
    anyhow::ensure!(
        socket.send_to(&bytes, target)? == bytes.len(),
        "Incomplete OSC datagram"
    );
    Ok(())
}
