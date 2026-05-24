use std::borrow::Cow;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::{timeout, Duration};

/// Read all bytes from `reader` and return a `String`.  If the total
/// exceeds `max_bytes`, keep the head and tail with a truncation
/// marker in between.
pub async fn capture_stream<R>(mut reader: R, max_bytes: usize) -> String
where
    R: AsyncRead + Unpin,
{
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];

    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }

    if buf.len() <= max_bytes {
        String::from_utf8_lossy(&buf).into_owned()
    } else {
        apply_truncation(buf, max_bytes)
    }
}

/// Timeout wrapper to prevent test hangs.
#[allow(dead_code)]
async fn with_timeout<F, T>(dur: Duration, f: F) -> T
where
    F: std::future::Future<Output = T>,
{
    timeout(dur, f)
        .await
        .expect("test timed out — possible latent hang")
}

fn apply_truncation(buf: Vec<u8>, max: usize) -> String {
    let marker = format!(" ... {} bytes truncated ... ", buf.len().saturating_sub(max));
    let marker_len = marker.len();

    // Reserve enough for head + marker + tail
    let head = (max.saturating_sub(marker_len)) / 2;
    let tail = max.saturating_sub(marker_len) - head;

    // UTF-8 safe: adjust to char boundaries
    let head = find_char_boundary(&buf, head);
    let tail_start = find_char_boundary_back(&buf, tail);

    let mut out = Vec::with_capacity(head + marker_len + (buf.len() - tail_start));
    out.extend_from_slice(&buf[..head]);
    out.extend_from_slice(marker.as_bytes());
    out.extend_from_slice(&buf[tail_start..]);

    String::from_utf8_lossy(&out).into_owned()
}

fn find_char_boundary(buf: &[u8], max: usize) -> usize {
    let mut pos = max.min(buf.len());
    while pos > 0 && !buf[pos].is_ascii() && (buf[pos] as i8) < 0 {
        // continuation byte: walk back to a leading byte
        pos -= 1;
    }
    pos
}

fn find_char_boundary_back(buf: &[u8], keep: usize) -> usize {
    let mut pos = buf.len().saturating_sub(keep);
    while pos < buf.len() && !buf[pos].is_ascii() && (buf[pos] as i8) < 0 {
        pos += 1;
    }
    pos
}

// ------------------------------------------------------------------
// Shell quoting helpers
// ------------------------------------------------------------------

/// Quote `s` for safe use as a single shell word when passed to `sh -c`.
pub fn shell_quote(s: &str) -> Cow<'_, str> {
    if s.is_empty() {
        return Cow::Borrowed("''");
    }
    if s.bytes().all(|b| {
        matches!(
            b,
            b'a'..=b'z'
                | b'A'..=b'Z'
                | b'0'..=b'9'
                | b'-'
                | b'_'
                | b'.'
                | b'/'
                | b'@'
                | b'+'
                | b'%'
                | b'='
        )
    }) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn capture_small_output_intact() {
        with_timeout(Duration::from_secs(5), async {
            let (mut writer, reader) = tokio::io::duplex(64);
            writer.write_all(b"hello world").await.unwrap();
            drop(writer);

            let cap = capture_stream(reader, 1024).await;
            assert_eq!(cap, "hello world");
        })
        .await;
    }

    #[tokio::test]
    async fn capture_large_output_truncated() {
        with_timeout(Duration::from_secs(5), async {
            let (mut writer, reader) = tokio::io::duplex(64);
            let body: String = (0..4096).map(|i| (b'a' + (i % 26) as u8) as char).collect();
            let expected = body.clone();
            tokio::spawn(async move {
                writer.write_all(body.as_bytes()).await.unwrap();
            });

            let cap = capture_stream(reader, 512).await;
            assert!(cap.len() <= 600, "cap.len() = {}", cap.len());
            assert!(cap.starts_with(&expected[..100]));
            assert!(cap.contains("truncated"));
            assert!(cap.ends_with(&expected[expected.len() - 100..]));
        })
        .await;
    }

    #[tokio::test]
    async fn capture_empty() {
        with_timeout(Duration::from_secs(5), async {
            let (writer, reader) = tokio::io::duplex(64);
            drop(writer); // must drop to close the stream
            let cap = capture_stream(reader, 1024).await;
            assert_eq!(cap, "");
        })
        .await;
    }

    #[test]
    fn shell_quote_safe() {
        assert_eq!(shell_quote("foo/bar"), "foo/bar");
        assert_eq!(shell_quote("foo_bar-1.2.3"), "foo_bar-1.2.3");
    }

    #[test]
    fn shell_quote_spaces() {
        assert_eq!(
            shell_quote("file with spaces.ts"),
            "'file with spaces.ts'"
        );
    }

    #[test]
    fn shell_quote_single_quote() {
        assert_eq!(
            shell_quote("it's"),
            "'it'\\''s'"
        );
    }

    #[test]
    fn shell_quote_empty() {
        assert_eq!(shell_quote(""), "''");
    }
}
