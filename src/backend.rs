use std::{cell::Cell, future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use anyhow::ensure;
use gpui::{
    App, Context, Global, Task, Window,
    http_client::{AsyncBody, HttpClient, Method, Request, Response, Url, http::HeaderValue},
};
use quadrant_core::events::HostEvent;
#[cfg(feature = "launcher")]
use quadrant_core::events::LauncherAccess;
use quadrant_core::settings::Values;
use quadrant_host::QuadrantHost;
#[cfg(feature = "launcher")]
use quadrant_host::play_together::{hosting::Hosting, joining::Joining, worlds::OpenWorld};

use crate::remote_images::is_trusted;
use tokio::{
    runtime::{Handle, Runtime},
    sync::{broadcast, oneshot},
};

/// Hands what `task` gives to the view that `cx` is of, if that is still there.
/// Dropping the returned task drops `task` with it.
pub fn then<T: 'static, R: 'static>(
    task: impl Future<Output = R> + 'static,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, R, &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |this, cx| then(this, result, cx));
    })
}

/// [`then`] for what needs the window of the view too.
pub fn then_in<T: 'static, R: 'static>(
    task: impl Future<Output = R> + 'static,
    window: &Window,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, R, &mut Window, &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        let result = task.await;
        let _ = this.update_in(cx, |this, window, cx| then(this, result, window, cx));
    })
}

/// The Quadrant host and the tokio runtime it runs on, shared by every view.
pub struct Backend {
    host: QuadrantHost,
    runtime: Runtime,
    /// Closes once the last change of the settings was made.
    changed: Cell<oneshot::Receiver<()>>,
    /// Held by each answer that is still awaited.
    #[cfg(test)]
    awaited: Arc<()>,
}

impl Global for Backend {}

impl Backend {
    pub fn new(host: QuadrantHost, runtime: Runtime) -> Self {
        Self {
            host,
            runtime,
            changed: Cell::new(oneshot::channel().1),
            #[cfg(test)]
            awaited: Arc::default(),
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// For tests that change something behind the app's back.
    #[cfg(test)]
    pub fn host(&self) -> QuadrantHost {
        self.host.clone()
    }

    /// Whether the app has every answer it asked for with [`Self::run`].
    #[cfg(test)]
    pub fn has_answered(&self) -> bool {
        Arc::strong_count(&self.awaited) == 1
    }

    /// Runs `f` on the tokio runtime and hands its result back as a gpui task.
    ///
    /// This is the only way from gpui code to tokio. Dropping the returned task
    /// stops waiting for the result but does not cancel the host call.
    pub fn run<T, Fut>(
        &self,
        cx: &App,
        f: impl FnOnce(QuadrantHost) -> Fut,
    ) -> Task<anyhow::Result<T>>
    where
        T: Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let answer = self.start(cx, f);
        #[cfg(test)]
        let answer = cx.background_executor().spawn({
            let awaited = self.awaited.clone();
            async move {
                let _awaited = awaited;
                answer.await
            }
        });
        answer
    }

    /// [`Self::run`] for what the user is asked for in the browser meanwhile, and
    /// for what nobody waits for.
    pub fn start<T, Fut>(
        &self,
        cx: &App,
        f: impl FnOnce(QuadrantHost) -> Fut,
    ) -> Task<anyhow::Result<T>>
    where
        T: Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let job = self.runtime.spawn(f(self.host.clone()));
        cx.background_executor().spawn(async move { job.await? })
    }

    /// Changes the settings after every change that was asked for here before,
    /// since the runtime would make them in any order.
    pub fn change_settings(
        &self,
        cx: &App,
        change: impl FnOnce(&mut Values) + Send + 'static,
    ) -> Task<anyhow::Result<()>> {
        let (done, changed) = oneshot::channel();
        let before = self.changed.replace(changed);
        self.run(cx, |host| async move {
            let _done: oneshot::Sender<()> = done;
            let _ = before.await;
            host.change_settings(change)
        })
    }

    /// [`Self::change_settings`] for a change nobody waits for. See
    /// [`Self::run_logged`].
    pub fn save(
        &self,
        cx: &App,
        what: &'static str,
        change: impl FnOnce(&mut Values) + Send + 'static,
    ) {
        Self::log_failure(cx, what, self.change_settings(cx, change));
    }

    /// Runs a background job nobody waits for. A failure (a
    /// `config.json` the Tauri app holds locked, a read-only folder) is
    /// logged as `Couldn't {what}` instead of being lost with the dropped
    /// task.
    pub fn run_logged<Fut>(&self, cx: &App, what: &'static str, f: impl FnOnce(QuadrantHost) -> Fut)
    where
        Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        Self::log_failure(cx, what, self.start(cx, f));
    }

    fn log_failure(cx: &App, what: &'static str, task: Task<anyhow::Result<()>>) {
        cx.spawn(async move |_| {
            if let Err(error) = task.await {
                log::warn!("Couldn't {what}: {error:#}");
            }
        })
        .detach();
    }

    /// What the host reports, for [`crate::events`] to hand out. `tokio::sync`
    /// channels need no tokio runtime to receive on, so gpui tasks can await
    /// this directly.
    pub fn subscribe_events(&self) -> broadcast::Receiver<HostEvent> {
        self.host.subscribe_events()
    }

    /// The folder of the pictures that the user chose for icons.
    pub fn pictures(&self) -> PathBuf {
        self.host.pictures()
    }

    /// For [`crate::launcher`]: what there is of it, and whether there is no
    /// other. The host has it in memory, so nothing waits.
    #[cfg(feature = "launcher")]
    pub fn launcher_access(&self) -> (LauncherAccess, bool) {
        let launcher = self.host.launcher();
        (launcher.access(), launcher.is_only())
    }

    /// For [`crate::social`]. The host has both in memory.
    pub fn shows_social(&self) -> bool {
        self.host.shows_social()
    }

    #[cfg(feature = "launcher")]
    pub fn shows_play_together(&self) -> bool {
        self.host.shows_play_together()
    }

    /// For [`crate::play_together`]: the worlds that are open here, the one that
    /// friends are let into, and the one of somebody else.
    #[cfg(feature = "launcher")]
    pub fn play_together(&self) -> (Vec<OpenWorld>, Option<Hosting>, Option<Joining>) {
        let host = &self.host;
        (host.open_worlds(), host.hosting(), host.joining())
    }

    /// Takes the user out of the worlds they play in with others, and waits for
    /// the server to hear of it: what a quit only starts ends with the process.
    #[cfg(feature = "launcher")]
    pub fn stop_playing_together(&self) {
        self.runtime.block_on(self.host.stop_playing_together());
    }

    /// Names the sign-in, which is another one for the next account.
    pub fn last_login(&self) -> Option<String> {
        self.host.last_login()
    }

    /// Has the host stop copying instances.
    #[cfg(feature = "launcher")]
    pub fn give_up_copies(&self) {
        self.host.launcher().give_up_copies();
    }

    /// Has the game of `id` start without waiting for its backups.
    #[cfg(feature = "launcher")]
    pub fn skip_backups(&self, id: &str) {
        self.host.launcher().skip_backups(id);
    }

    /// The client gpui's `img(url)` downloads remote images with. It runs
    /// each request on this runtime, as `run` does.
    pub fn http_client(&self) -> Arc<dyn HttpClient> {
        let client = quadrant_core::http::client_builder()
            // A CDN's redirect to another host is not followed.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if is_trusted(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .connect_timeout(Duration::from_secs(10))
            // A stalled transfer ends soon; a slow but moving screenshot
            // gets longer.
            .read_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(120))
            .build()
            // Any other client would load images past the user's proxy.
            .expect("the image client's options are fixed");
        Arc::new(ImageFetcher {
            runtime: self.runtime.handle().clone(),
            client,
            allowed: is_trusted,
            user_agent: HeaderValue::from_static(concat!(
                "QuadrantMC/",
                env!("CARGO_PKG_NAME"),
                "/v",
                env!("CARGO_PKG_VERSION")
            )),
        })
    }
}

/// The largest image body fetched. Icons and screenshots are well under it;
/// anything bigger is not an image worth decoding.
const MAX_IMAGE_BYTES: usize = 16 << 20;

/// Fetches mod icons and screenshots from the addresses `allowed` accepts,
/// within a timeout and [`MAX_IMAGE_BYTES`]. gpui only ever GETs images, so
/// the request body is not forwarded.
struct ImageFetcher {
    runtime: Handle,
    client: reqwest::Client,
    allowed: fn(&Url) -> bool,
    user_agent: HeaderValue,
}

type HttpResult = anyhow::Result<Response<AsyncBody>>;

impl HttpClient for ImageFetcher {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> Pin<Box<dyn Future<Output = HttpResult> + Send>> {
        let method = request.method().clone();
        let url = Url::parse(&request.uri().to_string());
        let allowed = self.allowed;
        let fetch = self
            .client
            .get(request.uri().to_string())
            .header(reqwest::header::USER_AGENT, self.user_agent.clone());
        let job = self.runtime.spawn(async move {
            ensure!(method == Method::GET, "only GET requests are supported");
            ensure!(
                url.is_ok_and(|url| allowed(&url)),
                "images load only from the providers' CDNs"
            );
            let mut response = fetch.send().await?;
            let status = response.status();
            let too_big = || anyhow::anyhow!("image larger than {MAX_IMAGE_BYTES} bytes");
            let length = response.content_length().unwrap_or(0);
            if usize::try_from(length).map_or(true, |length| length > MAX_IMAGE_BYTES) {
                return Err(too_big());
            }
            let mut body = Vec::with_capacity(length as usize);
            while let Some(chunk) = response.chunk().await? {
                if body.len() + chunk.len() > MAX_IMAGE_BYTES {
                    return Err(too_big());
                }
                body.extend_from_slice(&chunk);
            }
            Ok((status, body))
        });
        Box::pin(async move {
            let (status, body) = job.await??;
            Ok(Response::builder()
                .status(status.as_u16())
                .body(AsyncBody::from(body))?)
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::AsyncReadExt as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// Serves one response per body, in turn, with its length declared.
    fn serve(runtime: &Runtime, bodies: Vec<(usize, &'static [u8])>) -> String {
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let address = listener.local_addr().unwrap();
        runtime.spawn(async move {
            for (length, body) in bodies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let _ = socket.read(&mut request).await;
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body).await;
            }
        });
        format!("http://{address}/icon.png")
    }

    #[test]
    fn an_image_over_the_cap_is_refused_before_its_body() {
        let runtime = Runtime::new().unwrap();
        let url = serve(&runtime, vec![(MAX_IMAGE_BYTES + 1, b""), (3, b"png")]);
        let fetcher = ImageFetcher {
            runtime: runtime.handle().clone(),
            client: reqwest::Client::new(),
            allowed: |_| true,
            user_agent: HeaderValue::from_static("test"),
        };
        let get = || Request::get(url.as_str()).body(AsyncBody::empty()).unwrap();
        let Err(refused) = futures::executor::block_on(fetcher.send(get())) else {
            panic!("an image over the cap was fetched");
        };
        assert!(refused.to_string().contains("larger than"), "{refused}");
        let mut response = futures::executor::block_on(fetcher.send(get())).unwrap();
        let mut body = Vec::new();
        futures::executor::block_on(response.body_mut().read_to_end(&mut body)).unwrap();
        assert_eq!(body, b"png");
    }

    #[test]
    fn an_address_off_the_cdns_is_never_requested() {
        let runtime = Runtime::new().unwrap();
        let url = serve(&runtime, vec![(3, b"png")]);
        let fetcher = ImageFetcher {
            runtime: runtime.handle().clone(),
            client: reqwest::Client::new(),
            allowed: is_trusted,
            user_agent: HeaderValue::from_static("test"),
        };
        let request = Request::get(url.as_str()).body(AsyncBody::empty()).unwrap();
        let Err(refused) = futures::executor::block_on(fetcher.send(request)) else {
            panic!("an address off the CDNs was fetched");
        };
        assert!(refused.to_string().contains("CDNs"), "{refused}");
    }
}
