use std::{net::SocketAddrV4, time::Duration};

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
pub struct ClipObservation {
    pub layer_id: u64,
    pub expected_clip_id: u64,
    pub active_clip_id: u64,
    pub matches: bool,
}

#[derive(serde::Deserialize)]
struct ActiveClip {
    id: u64,
}

pub async fn observe(
    endpoint: SocketAddrV4,
    layer_id: u64,
    expected_clip_id: u64,
) -> Result<ClipObservation, String> {
    if endpoint.port() == 0
        || endpoint.ip().is_unspecified()
        || endpoint.ip().is_broadcast()
        || endpoint.ip().is_multicast()
        || layer_id == 0
        || expected_clip_id == 0
    {
        return Err(
            "Enter a unicast IPv4 receiver with a valid port and positive layer and clip IDs."
                .into(),
        );
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| "Could not initialize the Resolume HTTP client.")?;
    let mut response = client
        .get(format!(
            "http://{endpoint}/api/v1/composition/layers/by-id/{layer_id}/clips/active"
        ))
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                "Resolume did not respond in time. Check the IP, port and Webserver settings."
            } else {
                "Could not reach Resolume. Check that its Webserver is enabled and reachable."
            }
        })?;
    match response.status().as_u16() {
        200 => {}
        404 => return Err(format!("Resolume returned 404 for layer {layer_id}. Check the layer ID, active clip and API version.")),
        401 | 403 => return Err("Resolume denied the status request. Check Webserver permissions.".into()),
        status => return Err(format!("Resolume returned HTTP {status}. Clip status is unknown.")),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Resolume status response was interrupted.")?
    {
        if body.len() + chunk.len() > 512 * 1024 {
            return Err("Resolume status response exceeded the size limit.".into());
        }
        body.extend_from_slice(&chunk);
    }
    let clip: ActiveClip = serde_json::from_slice(&body)
        .map_err(|_| "Resolume did not return a valid active clip ID.")?;
    if clip.id == 0 {
        return Err("Resolume did not report an active clip.".into());
    }
    Ok(ClipObservation {
        layer_id,
        expected_clip_id,
        active_clip_id: clip.id,
        matches: expected_clip_id == clip.id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn mock(status: &str, payload: &str) -> SocketAddrV4 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(connection.read_u8().await.unwrap());
            }
            assert!(headers
                .starts_with(b"GET /api/v1/composition/layers/by-id/42/clips/active HTTP/1.1"));
            connection.write_all(response.as_bytes()).await.unwrap();
        });
        address
    }

    #[tokio::test]
    async fn distinguishes_observed_clip_from_an_unrelated_clip_or_network_ack() {
        let address = mock("200 OK", r#"{"id":112}"#).await;
        assert!(observe(address, 42, 112).await.unwrap().matches);
        let address = mock("200 OK", r#"{"id":229}"#).await;
        let result = observe(address, 42, 112).await.unwrap();
        assert_eq!(result.active_clip_id, 229);
        assert!(!result.matches);
        let address = mock("200 OK", r#"{"ack":true}"#).await;
        assert!(observe(address, 42, 112)
            .await
            .unwrap_err()
            .contains("valid active clip ID"));
        let address = mock("404 Not Found", "{}").await;
        assert!(observe(address, 42, 112).await.unwrap_err().contains("404"));
    }
}
