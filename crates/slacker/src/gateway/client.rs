//! `NSURLSession` HTTP client bridged to Tokio via `tokio::sync::oneshot`.
//!
//! Uses an ephemeral `NSURLSession` so system proxy settings and macOS Keychain
//! TLS trust work out of the box without persisting cookies, caches, or credentials.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSString, NSURL, NSURLErrorTimedOut,
    NSURLRequestCachePolicy, NSURLResponse, NSURLSession, NSURLSessionConfiguration,
    NSURLSessionDataTask,
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::error::GatewayError;
use super::token::Token;

/// Default per-request timeout on `NSURLSession`.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Default per-resource timeout on `NSURLSession`.
pub(crate) const RESOURCE_TIMEOUT: Duration = Duration::from_secs(20);

const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Raw HTTP response returned by [`HttpClient`].
#[derive(Debug)]
pub(crate) struct HttpResponse {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

/// Async HTTP client backed by macOS `NSURLSession`.
#[derive(Debug)]
pub(crate) struct HttpClient {
    session: Retained<NSURLSession>,
    request_timeout: Duration,
}

impl HttpClient {
    /// Creates an ephemeral `NSURLSession` with custom request and resource timeouts.
    pub(crate) fn with_timeouts(request_timeout: Duration, resource_timeout: Duration) -> Self {
        let config = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        config.setTimeoutIntervalForRequest(request_timeout.as_secs_f64());
        config.setTimeoutIntervalForResource(resource_timeout.as_secs_f64());
        config.setURLCache(None);
        config.setHTTPShouldSetCookies(false);
        let session = NSURLSession::sessionWithConfiguration(&config);
        Self {
            session,
            request_timeout,
        }
    }

    /// Starts a non-streaming JSON `POST` and returns a `Send` future that resolves
    /// when the `NSURLSession` completion handler fires.
    ///
    /// Splitting request construction from `.await` lets callers drop any lock
    /// guarding `token` before awaiting network I/O without cloning the token.
    pub(crate) fn start_post(
        &self,
        endpoint: &str,
        token: &Token,
        body: &[u8],
    ) -> Result<PendingPost, GatewayError> {
        let url_str = NSString::from_str(endpoint);
        let url = NSURL::URLWithString(&url_str)
            .ok_or_else(|| GatewayError::NotConfigured("invalid gateway endpoint URL".into()))?;

        let request = NSMutableURLRequest::requestWithURL_cachePolicy_timeoutInterval(
            &url,
            NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
            self.request_timeout.as_secs_f64(),
        );
        request.setHTTPMethod(&NSString::from_str("POST"));
        request.setValue_forHTTPHeaderField(
            Some(&NSString::from_str("application/json")),
            &NSString::from_str("Content-Type"),
        );
        request.setValue_forHTTPHeaderField(
            Some(&NSString::from_str(ANTHROPIC_VERSION)),
            &NSString::from_str("anthropic-version"),
        );

        let bearer = Zeroizing::new(format!("Bearer {}", token.expose()));
        request.setValue_forHTTPHeaderField(
            Some(&NSString::from_str(bearer.as_str())),
            &NSString::from_str("Authorization"),
        );
        request.setValue_forHTTPHeaderField(
            Some(&NSString::from_str(token.expose())),
            &NSString::from_str("x-api-key"),
        );
        drop(bearer);

        let body_data = NSData::from_vec(body.to_vec());
        request.setHTTPBody(Some(&body_data));

        let (tx, rx) = oneshot::channel::<Result<HttpResponse, GatewayError>>();
        let sender = Mutex::new(Some(tx));
        let block = RcBlock::new(
            move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
                let tx = {
                    let Ok(mut slot) = sender.lock() else {
                        return;
                    };
                    slot.take()
                };
                let Some(tx) = tx else {
                    return;
                };
                let result = decode_callback(data, response, error);
                let _ = tx.send(result);
            },
        );

        // SAFETY: `RcBlock` owns its captured `Mutex<Option<oneshot::Sender<_>>>`,
        // which is `Send + Sync + 'static`, so the completion handler is safe to
        // invoke on NSURLSession's background delegate queue.
        let task = unsafe {
            self.session
                .dataTaskWithRequest_completionHandler(&request, &block)
        };
        task.resume();

        Ok(PendingPost {
            task: CancelOnDrop(Some(task)),
            rx,
        })
    }
}

impl Drop for HttpClient {
    fn drop(&mut self) {
        self.session.finishTasksAndInvalidate();
    }
}

/// In-flight `NSURLSessionDataTask` bridged to a `tokio::sync::oneshot` receiver.
///
/// Cancels the underlying task if dropped before completion (for example, when
/// the outer 30 s `tokio::time::timeout` elapses).
pub(crate) struct PendingPost {
    task: CancelOnDrop,
    rx: oneshot::Receiver<Result<HttpResponse, GatewayError>>,
}

impl Future for PendingPost {
    type Output = Result<HttpResponse, GatewayError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.rx).poll(cx) {
            Poll::Ready(Ok(result)) => {
                self.task.disarm();
                Poll::Ready(result)
            }
            Poll::Ready(Err(_)) => {
                self.task.disarm();
                Poll::Ready(Err(GatewayError::Network(
                    "response channel closed unexpectedly".into(),
                )))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

struct CancelOnDrop(Option<Retained<NSURLSessionDataTask>>);

impl CancelOnDrop {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.cancel();
        }
    }
}

fn decode_callback(
    data: *mut NSData,
    response: *mut NSURLResponse,
    error: *mut NSError,
) -> Result<HttpResponse, GatewayError> {
    if !error.is_null() {
        // SAFETY: `error` was checked non-null and is valid for the duration of
        // the NSURLSession completion handler invocation.
        let err = unsafe { &*error };
        if err.code() == NSURLErrorTimedOut {
            return Err(GatewayError::Timeout);
        }
        return Err(GatewayError::Network(
            err.localizedDescription().to_string(),
        ));
    }

    if response.is_null() {
        return Err(GatewayError::Network("missing HTTP response".into()));
    }
    // SAFETY: `response` was checked non-null and is valid for the duration of
    // the NSURLSession completion handler invocation.
    let resp_ref = unsafe { &*response };
    let http_resp = resp_ref
        .downcast_ref::<NSHTTPURLResponse>()
        .ok_or_else(|| GatewayError::Network("non-HTTP response received".into()))?;
    let status = u16::try_from(http_resp.statusCode())
        .map_err(|_| GatewayError::Network("invalid HTTP status code".into()))?;

    let body = if data.is_null() {
        Vec::new()
    } else {
        // SAFETY: `data` was checked non-null and is valid for the duration of
        // the NSURLSession completion handler invocation.
        let data_ref = unsafe { &*data };
        data_ref.to_vec()
    };

    Ok(HttpResponse { status, body })
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    const fn assert_send<T: Send>() {}
    assert_send_sync::<HttpClient>();
    assert_send::<PendingPost>();
};
