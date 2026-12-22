use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, TransportFault};

pub struct LocalTransport(reqwest::Client);

impl LocalTransport {
    pub fn new() -> Result<Self, reqwest::Error> {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map(Self)
    }
}

impl HttpTransport for LocalTransport {
    fn send(&self, request: reqwest::Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let failure = || TransportFault::new(ConnectionFailure::Routing);
            let response = self.0.execute(request).await.map_err(|_| failure())?;
            let status = response.status();
            let headers = response.headers().clone();
            let body = response.bytes().await.map_err(|_| failure())?.to_vec();
            Ok(HttpResponse { status, headers, body })
        })
    }
}
