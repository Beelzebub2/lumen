//! Switch from a small WebSocket decoder to the normal route limits only after
//! the existing handshake succeeds. Keep any already-read bytes across that switch.
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

const PROOF_BYTES: usize = 8 * 1024;
const PROOF_WIRE_BYTES: usize = 32 * 1024; // Includes masking, framing and fragmentation.

fn config(limit: usize) -> WebSocketConfig {
    WebSocketConfig::default().max_message_size(Some(limit)).max_frame_size(Some(limit))
}

pub(crate) struct ProofIo<S> {
    input: BufReader<S>,
    left: usize,
}

pub(crate) async fn pending<S: AsyncRead + AsyncWrite + Unpin>(stream: S) -> WebSocketStream<ProofIo<S>> {
    let io = ProofIo { input: BufReader::with_capacity(4096, stream), left: PROOF_WIRE_BYTES };
    WebSocketStream::from_raw_socket(io, Role::Server, Some(config(PROOF_BYTES).read_buffer_size(16))).await
}

pub(crate) async fn established<S: AsyncRead + AsyncWrite + Unpin>(
    pending: WebSocketStream<ProofIo<S>>, limit: usize,
) -> WebSocketStream<S> {
    let input = pending.into_inner().input;
    let buffered = input.buffer().to_vec();
    WebSocketStream::from_partially_read(input.into_inner(), buffered, Role::Server, Some(config(limit))).await
}

// WebSocketStream cannot change a live decoder's limits or export its read-ahead.
// During the single small proof, the TCP reader batches reads, but the decoder
// consumes bytes one at a time so it cannot swallow the next protocol phase.
impl<S: AsyncRead + Unpin> AsyncRead for ProofIo<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if out.remaining() == 0 { return Poll::Ready(Ok(())); }
        if self.left == 0 { return Poll::Ready(Err(io::Error::other("handshake too large"))); }
        let bytes = std::task::ready!(Pin::new(&mut self.input).poll_fill_buf(cx))?;
        if let Some(first) = bytes.first() {
            out.put_slice(std::slice::from_ref(first));
            Pin::new(&mut self.input).consume(1);
            self.left -= 1;
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for ProofIo<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(self.input.get_mut()).poll_write(cx, data)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.input.get_mut()).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.input.get_mut()).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    #[tokio::test]
    async fn wire_budget_counts_bytes_but_leaves_the_read_ahead_alone() {
        use tokio::io::AsyncReadExt;
        let mut io = ProofIo { input: BufReader::new(&b"abcde"[..]), left: 3 };
        let mut got = [0; 3];
        io.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"abc");
        assert_eq!(io.read_u8().await.unwrap_err().kind(), io::ErrorKind::Other);
        assert_eq!(io.input.buffer(), b"de");
    }

    #[tokio::test]
    async fn promotion_preserves_read_ahead_and_full_session_payloads() {
        let (srv, cli) = tokio::io::duplex(128 * 1024);
        let mut srv = pending(srv).await;
        assert_eq!(srv.get_config().max_frame_size, Some(PROOF_BYTES));
        assert_eq!(srv.get_config().max_message_size, Some(PROOF_BYTES));
        let mut cli = WebSocketStream::from_raw_socket(cli, Role::Client, None).await;
        cli.send(Message::text("proof fixture")).await.unwrap();
        cli.send(Message::binary(vec![42; PROOF_BYTES + 512])).await.unwrap();
        assert_eq!(srv.next().await.unwrap().unwrap(), Message::text("proof fixture"));
        assert!(!srv.get_ref().input.buffer().is_empty(), "exercise the buffered handoff");
        let mut srv = established(srv, 256 * 1024).await;
        assert_eq!(srv.get_config().max_message_size, Some(256 * 1024));
        assert_eq!(srv.next().await.unwrap().unwrap().into_data().len(), PROOF_BYTES + 512);
    }
}
