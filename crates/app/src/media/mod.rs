//! Link previews: images inline, cards for pages and videos. Loaded on click unless allowed.

pub mod fetch;
#[cfg(not(target_family = "wasm"))]
pub mod poster;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, Image, ImageFormat, SharedString, Task,
};
use indexmap::IndexMap;
use url::Url;
use yap_core::media::{self, ImageKind, MediaKind};

pub type MediaId = u64;

/// Loaded items kept in memory; older ones go back to "click to load".
const KEEP_LOADED: usize = 256;

#[derive(Clone)]
pub enum MediaState {
    ClickToLoad,
    Loading,
    Image(Arc<Image>),
    Card {
        title: SharedString,
        site: Option<SharedString>,
        poster: Option<Arc<Image>>,
        video: bool,
    },
    Failed(SharedString),
}

pub struct MediaItem {
    pub url: Url,
    pub kind: MediaKind,
    pub state: MediaState,
}

#[derive(Clone, Default)]
pub struct FetchSettings {
    pub max_bytes: u64,
    pub gateway_url: String,
}

pub struct MediaStore {
    items: IndexMap<MediaId, MediaItem>,
    by_url: HashMap<String, MediaId>,
    next: MediaId,
    loaded: VecDeque<MediaId>,
    tasks: HashMap<MediaId, Task<()>>,
    pub settings: FetchSettings,
}

pub struct GlobalMedia(pub Entity<MediaStore>);

impl Global for GlobalMedia {}

pub fn store(cx: &App) -> Entity<MediaStore> {
    cx.global::<GlobalMedia>().0.clone()
}

impl MediaStore {
    pub fn new(settings: FetchSettings) -> MediaStore {
        MediaStore {
            items: IndexMap::new(),
            by_url: HashMap::new(),
            next: 1,
            loaded: VecDeque::new(),
            tasks: HashMap::new(),
            settings,
        }
    }

    /// The same URL in several lines shares one item.
    pub fn id_for(&mut self, url: &Url) -> MediaId {
        if let Some(id) = self.by_url.get(url.as_str()) {
            return *id;
        }
        let id = self.next;
        self.next += 1;
        self.items.insert(
            id,
            MediaItem {
                url: url.clone(),
                kind: media::classify(url),
                state: MediaState::ClickToLoad,
            },
        );
        self.by_url.insert(url.to_string(), id);
        id
    }

    pub fn get(&self, id: MediaId) -> Option<&MediaItem> {
        self.items.get(&id)
    }

    pub fn load(&mut self, id: MediaId, cx: &mut Context<Self>) {
        let Some(item) = self.items.get_mut(&id) else {
            return;
        };
        if matches!(
            item.state,
            MediaState::Loading | MediaState::Image(_) | MediaState::Card { .. }
        ) {
            return;
        }
        item.state = MediaState::Loading;
        let (url, kind, settings) = (item.url.clone(), item.kind, self.settings.clone());
        let task = cx.spawn(async move |this, cx| {
            let state = load(url, kind, settings).await;
            let _ = this.update(cx, |store, cx| store.finish(id, state, cx));
        });
        self.tasks.insert(id, task);
        cx.notify();
    }

    fn finish(&mut self, id: MediaId, state: MediaState, cx: &mut Context<Self>) {
        self.tasks.remove(&id);
        let Some(item) = self.items.get_mut(&id) else {
            return;
        };
        let loaded = matches!(state, MediaState::Image(_) | MediaState::Card { .. });
        item.state = state;
        if loaded {
            self.loaded.retain(|held| *held != id);
            self.loaded.push_back(id);
            while self.loaded.len() > KEEP_LOADED {
                if let Some(old) = self.loaded.pop_front()
                    && let Some(item) = self.items.get_mut(&old)
                {
                    item.state = MediaState::ClickToLoad;
                }
            }
        }
        cx.notify();
    }
}

fn image(content_type: Option<&str>, bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = match media::image_format(content_type, &bytes)? {
        ImageKind::Png => ImageFormat::Png,
        ImageKind::Jpeg => ImageFormat::Jpeg,
        ImageKind::Gif => ImageFormat::Gif,
        ImageKind::Webp => ImageFormat::Webp,
        ImageKind::Bmp => ImageFormat::Bmp,
        ImageKind::Ico => ImageFormat::Ico,
        ImageKind::Svg => ImageFormat::Svg,
        ImageKind::Tiff => ImageFormat::Tiff,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn file_name(url: &Url) -> SharedString {
    url.path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| !s.is_empty())
        .map(|s| SharedString::from(s.to_string()))
        .unwrap_or_else(|| url.as_str().to_string().into())
}

async fn load(url: Url, kind: MediaKind, settings: FetchSettings) -> MediaState {
    match kind {
        MediaKind::Image => match fetch::fetch(url, settings.max_bytes, settings.gateway_url).await
        {
            Ok(fetched) => match image(fetched.content_type.as_deref(), fetched.bytes) {
                Some(image) => MediaState::Image(image),
                None => MediaState::Failed("Not an image".into()),
            },
            Err(error) => MediaState::Failed(error.into()),
        },
        MediaKind::Video => video_card(url).await,
        MediaKind::Page => page(url, settings).await,
    }
}

#[cfg(not(target_family = "wasm"))]
async fn video_card(url: Url) -> MediaState {
    let poster = poster::poster(url.clone())
        .await
        .ok()
        .and_then(|png| image(Some("image/png"), png));
    MediaState::Card {
        title: file_name(&url),
        site: url.host_str().map(|h| h.to_string().into()),
        poster,
        video: true,
    }
}

/// The gateway does not run ffmpeg: browser video cards have no poster.
#[cfg(target_family = "wasm")]
async fn video_card(url: Url) -> MediaState {
    MediaState::Card {
        title: file_name(&url),
        site: url.host_str().map(|h| h.to_string().into()),
        poster: None,
        video: true,
    }
}

async fn page(url: Url, settings: FetchSettings) -> MediaState {
    let fetched = match fetch::fetch(
        url.clone(),
        settings.max_bytes,
        settings.gateway_url.clone(),
    )
    .await
    {
        Ok(fetched) => fetched,
        Err(error) => return MediaState::Failed(error.into()),
    };
    let mime = fetched.mime().to_ascii_lowercase();
    let site = || url.host_str().map(|h| SharedString::from(h.to_string()));
    if mime.starts_with("image/") {
        return match image(fetched.content_type.as_deref(), fetched.bytes) {
            Some(image) => MediaState::Image(image),
            None => MediaState::Failed("Not an image".into()),
        };
    }
    if mime.starts_with("video/") {
        return video_card(url).await;
    }
    if mime != "text/html" && mime != "application/xhtml+xml" {
        return MediaState::Card {
            title: file_name(&url),
            site: site(),
            poster: None,
            video: false,
        };
    }
    let html = String::from_utf8_lossy(&fetched.bytes);
    let og = media::parse_opengraph(&html, &url);
    let poster = match og.image {
        Some(image_url) => {
            match fetch::fetch(image_url, settings.max_bytes, settings.gateway_url).await {
                Ok(fetched) => image(fetched.content_type.as_deref(), fetched.bytes),
                Err(_) => None,
            }
        }
        None => None,
    };
    MediaState::Card {
        title: og
            .title
            .map(SharedString::from)
            .unwrap_or_else(|| file_name(&url)),
        site: og.site_name.map(SharedString::from).or_else(site),
        poster,
        video: og.video.is_some(),
    }
}

/// Opens a video in the configured player, else the system handler (a new tab in the browser).
pub fn play(url: &Url, player: &str, cx: &mut App) -> Result<(), String> {
    #[cfg(not(target_family = "wasm"))]
    {
        let mut parts = player.split_whitespace();
        if let Some(program) = parts.next() {
            return std::process::Command::new(program)
                .args(parts)
                .arg(url.as_str())
                .spawn()
                .map(drop)
                .map_err(|e| format!("Cannot start {program}: {e}"));
        }
    }
    let _ = player;
    cx.open_url(url.as_str());
    Ok(())
}

pub fn init(settings: FetchSettings, cx: &mut App) {
    let store = cx.new(|_| MediaStore::new(settings));
    cx.set_global(GlobalMedia(store));
}
