//! The decoded images views draw: mod icons and screenshots from the providers,
//! and the pictures the user chose for icons.
//!
//! Without an image cache gpui keeps every image it ever loaded, decoded to
//! full-size BGRA (a 1080p screenshot is about 8 MB), and a failed load for
//! good. [`RemoteImages`] keeps them within [`BUDGET`], letting go of the
//! least recently drawn first, and asks for a failed image again after
//! [`RETRY_AFTER`].

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext as _, Entity, Global, ImageCache, ImageCacheError, ImageCacheItem, Img,
    IntoElement, RenderImage, RenderOnce, Resource, SharedUri, Window,
};
use url::Url;

use crate::motion::{self, FADE};

/// How many bytes of decoded images to keep.
const BUDGET: usize = 192 << 20;

/// An image drawn this recently is still on screen, or about to be again:
/// letting it go would only load it again. The cache may pass its budget
/// while that many are on screen.
const IN_USE: Duration = Duration::from_secs(2);

/// How long a failed load stands before the image is asked for again, so
/// an icon that failed offline or on a 5xx comes back.
const RETRY_AFTER: Duration = Duration::from_secs(30);

struct Entry {
    item: ImageCacheItem,
    last_used: Instant,
    /// When the load finished, once it has.
    settled: Option<Instant>,
    /// The decoded size, once it loaded.
    bytes: usize,
}

pub struct RemoteImages {
    entries: HashMap<u64, Entry>,
    /// The sum of the entries' `bytes`.
    bytes: usize,
}

struct GlobalImages(Entity<RemoteImages>);

impl Global for GlobalImages {}

/// Creates the app's image cache. Call once at startup.
pub fn install(cx: &mut App) {
    let images = cx.new(|_| RemoteImages {
        entries: HashMap::new(),
        bytes: 0,
    });
    cx.set_global(GlobalImages(images));
}

/// The cache `img` elements of remote images load through.
pub fn cache(cx: &App) -> Entity<RemoteImages> {
    cx.global::<GlobalImages>().0.clone()
}

/// The hosts images load from: the providers' CDNs. Icon and screenshot
/// addresses come from provider data and shared packs, which their authors
/// control, and any other host would learn the viewer's address.
const HOSTS: [&str; 4] = [
    "cdn.modrinth.com",
    "media.forgecdn.net",
    "edge.forgecdn.net",
    "mediafilez.forgecdn.net",
];

/// Whether `url` is an https address on a provider CDN.
pub fn is_trusted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| HOSTS.contains(&host))
}

/// Whether [`img`] asks for the image at `url`.
pub fn can_load(url: &str) -> bool {
    address(url).is_some()
}

/// The address an image at `url` loads from, if it is on a provider CDN.
fn address(url: &str) -> Option<SharedUri> {
    let url = Url::parse(url.trim()).ok().filter(is_trusted)?;
    Some(url.to_string().into())
}

/// What `draw` makes of the image at `url` and of how far it has faded in, from
/// 0 to 1. There is none while it loads, when it fails, and for an address that
/// isn't on a provider CDN, which nobody asks. One that is loaded as this is
/// first drawn is there at once.
pub fn img<E, F>(url: &str, draw: F) -> impl IntoElement + use<E, F>
where
    E: IntoElement + 'static,
    F: FnOnce(Option<Img>, f32) -> E + 'static,
{
    CachedImage {
        resource: address(url).map(Resource::Uri),
        draw,
    }
}

/// [`img`] of a file on this computer that Quadrant made itself.
pub fn file<E, F>(path: PathBuf, draw: F) -> impl IntoElement + use<E, F>
where
    E: IntoElement + 'static,
    F: FnOnce(Option<Img>, f32) -> E + 'static,
{
    CachedImage {
        resource: Some(Resource::Path(path.into())),
        draw,
    }
}

#[derive(IntoElement)]
struct CachedImage<E, F>
where
    E: IntoElement + 'static,
    F: FnOnce(Option<Img>, f32) -> E + 'static,
{
    resource: Option<Resource>,
    draw: F,
}

impl<E, F> RenderOnce for CachedImage<E, F>
where
    E: IntoElement + 'static,
    F: FnOnce(Option<Img>, f32) -> E + 'static,
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(resource) = self.resource else {
            return (self.draw)(None, 0.);
        };
        let loaded = cache(cx).update(cx, |images, cx| images.load(&resource, window, cx));
        let image = loaded.and_then(Result::ok).map(gpui::img);
        let id = ("remote-image", gpui::hash(&resource));
        let share = motion::arrived(id, image.is_some(), FADE, window, cx);
        (self.draw)(image, share)
    }
}

/// The bytes `image` takes decoded, every frame of it.
fn decoded_size(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|frame| image.as_bytes(frame).map_or(0, <[u8]>::len))
        .sum()
}

/// Which images to let go of so `total` bytes fit in `budget`: the least
/// recently used first, never one used within [`IN_USE`] of `now`.
/// `images` are each image's key, decoded size and last use.
fn victims(
    images: impl IntoIterator<Item = (u64, usize, Instant)>,
    mut total: usize,
    budget: usize,
    now: Instant,
) -> Vec<u64> {
    if total <= budget {
        return Vec::new();
    }
    let mut idle: Vec<_> = images
        .into_iter()
        .filter(|&(_, bytes, last_used)| bytes > 0 && now.duration_since(last_used) >= IN_USE)
        .collect();
    idle.sort_by_key(|&(_, _, last_used)| last_used);
    let mut victims = Vec::new();
    for (key, bytes, _) in idle {
        if total <= budget {
            break;
        }
        total -= bytes;
        victims.push(key);
    }
    victims
}

impl RemoteImages {
    /// Drops the images at `urls`, so the next draw downloads and decodes
    /// them again.
    #[cfg(any(test, feature = "perf"))]
    pub fn forget(&mut self, urls: &[gpui::SharedString], window: &mut Window, cx: &mut App) {
        for address in urls.iter().filter_map(|url| address(url)) {
            self.remove(gpui::hash(&Resource::Uri(address)), window, cx);
        }
    }

    fn remove(&mut self, key: u64, window: &mut Window, cx: &mut App) {
        if let Some(entry) = self.entries.remove(&key) {
            self.bytes -= entry.bytes;
            if let Some(Ok(image)) = entry.item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }

    /// Lets go of the images [`victims`] picks, and of failures that have
    /// stood long enough to be asked for again.
    fn evict(&mut self, now: Instant, window: &mut Window, cx: &mut App) {
        let images = self
            .entries
            .iter()
            .map(|(key, entry)| (*key, entry.bytes, entry.last_used));
        for key in victims(images, self.bytes, BUDGET, now) {
            self.remove(key, window, cx);
        }
        self.entries.retain(|_, entry| !failed_long_ago(entry, now));
    }
}

fn failed_long_ago(entry: &Entry, now: Instant) -> bool {
    matches!(entry.item.get(), Some(Err(_)))
        && entry
            .settled
            .is_some_and(|settled| now.duration_since(settled) >= RETRY_AFTER)
}

impl ImageCache for RemoteImages {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let now = Instant::now();
        let key = gpui::hash(resource);
        if self
            .entries
            .get(&key)
            .is_some_and(|entry| failed_long_ago(entry, now))
        {
            self.entries.remove(&key);
        }
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            item: ImageCacheItem::new(resource, cx),
            last_used: now,
            settled: None,
            bytes: 0,
        });
        entry.last_used = now;
        let result = entry.item.use_image(window);
        if entry.settled.is_none()
            && let Some(result) = &result
        {
            entry.settled = Some(now);
            if let Ok(image) = result {
                entry.bytes = decoded_size(image);
                self.bytes += entry.bytes;
                self.evict(now, window, cx);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        rc::Rc,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use futures::channel::oneshot;
    use gpui::{
        AnyElement, Context, ParentElement as _, Render, Styled as _, TestAppContext, div,
        http_client::{FakeHttpClient, Response},
    };

    use super::*;
    use crate::test_app::{at_rest, change, frame, stage};

    struct Icon;

    const ICON: &str = "https://cdn.modrinth.com/data/AANobbMI/an icon.png";

    impl Render for Icon {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            img(ICON, |icon, _| {
                div().children(icon.map(|icon| icon.size_8()))
            })
        }
    }

    #[gpui::test]
    fn a_forgotten_image_is_downloaded_again(cx: &mut gpui::TestAppContext) {
        let downloads = Arc::new(AtomicUsize::new(0));
        let counted = downloads.clone();
        let server = FakeHttpClient::create(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            async {
                let icon = include_bytes!("../packaging/icons/32x32.png").to_vec();
                Ok(Response::builder().status(200).body(icon.into())?)
            }
        });
        cx.update(|cx| {
            install(cx);
            cx.set_http_client(server);
        });
        let (view, cx) = cx.add_window_view(|_, _| Icon);
        let images = cx.update(|_, cx| cache(cx));
        let drawn = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            let bytes = images.read_with(cx, |images, _| images.bytes);
            (downloads.load(Ordering::SeqCst), bytes)
        };
        let size = 32 * 32 * 4;
        assert_eq!(drawn(cx), (1, size));
        assert_eq!(drawn(cx), (1, size));
        images.update_in(cx, |images, window, cx| {
            images.forget(&[ICON.into()], window, cx);
        });
        assert_eq!(drawn(cx), (2, size));
    }

    /// Whether the icon is drawn, and what a frame then made of it.
    type State = (bool, Rc<Cell<Option<(bool, f32)>>>);

    fn draw((drawn, seen): &mut State, _: &mut Window, _: &mut App) -> AnyElement {
        seen.set(None);
        let icons = drawn.then(|| {
            let seen = seen.clone();
            img(ICON, move |icon, share| {
                seen.set(Some((icon.is_some(), share)));
                div().children(icon.map(|icon| icon.size_8()))
            })
        });
        div().children(icons).into_any_element()
    }

    #[gpui::test]
    fn an_icon_fades_in_once_as_it_loads(cx: &mut TestAppContext) {
        for still in [false, true] {
            let (answer, asked) = oneshot::channel::<()>();
            let asked = Mutex::new(Some(asked));
            let server = FakeHttpClient::create(move |_| {
                let asked = asked.lock().unwrap().take().expect("asked for once");
                async {
                    asked.await?;
                    let icon = include_bytes!("../packaging/icons/32x32.png").to_vec();
                    Ok(Response::builder().status(200).body(icon.into())?)
                }
            });
            cx.update(|cx| {
                cx.set_reduce_motion(still);
                install(cx);
                cx.set_http_client(server);
            });
            let ms = Duration::from_millis;
            let (view, cx) = stage(cx, (true, Rc::default()) as State, draw);
            let seen = |cx: &gpui::VisualTestContext| view.read_with(cx, |v, _| v.state.1.get());
            assert_eq!(seen(cx), Some((false, 0.)));
            assert!(!frame(cx, ms(50)), "nothing moves while it loads");

            answer.send(()).unwrap();
            cx.run_until_parked();
            if still {
                assert_eq!(seen(cx), Some((true, 1.)));
                assert!(!frame(cx, ms(50)));
                continue;
            }
            assert_eq!(seen(cx), Some((true, 0.)));
            assert!(frame(cx, ms(60)));
            let (_, midway) = seen(cx).unwrap();
            assert!(midway > 0.1 && midway < 0.9, "{midway}");
            at_rest(cx);
            assert_eq!(seen(cx), Some((true, 1.)));
            assert!(!frame(cx, ms(50)), "nothing asks for frames");

            // Scrolled away and back, or drawn on another page.
            for drawn in [false, true] {
                change(&view, cx, |state| state.0 = drawn);
                assert_eq!(seen(cx), drawn.then_some((true, 1.)));
                assert!(!frame(cx, ms(50)));
            }
        }
    }

    #[test]
    fn only_provider_cdns_over_https_are_trusted() {
        let trusted = |url: &str| Url::parse(url).is_ok_and(|url| is_trusted(&url));
        for url in [
            "https://cdn.modrinth.com/data/AANobbMI/icon.png",
            "https://media.forgecdn.net/avatars/1/2/3.png",
            "https://mediafilez.forgecdn.net/files/1/2/shot.png",
        ] {
            assert!(trusted(url), "{url}");
        }
        for url in [
            "http://cdn.modrinth.com/icon.png",
            "https://tracker.example/pixel.gif",
            "https://cdn.modrinth.com.evil.example/icon.png",
            "https://evil.example/cdn.modrinth.com/icon.png",
            "https://user@evil.example@cdn.modrinth.com/",
            "https://user:pass@cdn.modrinth.com/icon.png",
            "https://127.0.0.1/icon.png",
            "file:///C:/icon.png",
        ] {
            assert!(!trusted(url), "{url}");
        }
    }

    #[test]
    fn the_least_recently_drawn_go_first_until_the_rest_fit() {
        let now = Instant::now() + Duration::from_secs(60);
        let ago = |secs| now - Duration::from_secs(secs);
        let images = [(1, 40, ago(30)), (2, 40, ago(10)), (3, 40, ago(20))];
        assert_eq!(victims(images, 120, 100, now), [1]);
        assert_eq!(victims(images, 120, 50, now), [1, 3]);
        assert!(victims(images, 120, 120, now).is_empty());
    }

    #[test]
    fn images_on_screen_and_loads_in_flight_stay() {
        let now = Instant::now() + Duration::from_secs(60);
        let images = [
            (1, 40, now - Duration::from_millis(500)),
            (2, 0, now - Duration::from_secs(30)),
            (3, 40, now - Duration::from_secs(30)),
        ];
        assert_eq!(victims(images, 200, 0, now), [3]);
    }
}
