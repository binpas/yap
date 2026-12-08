//! Media link rules: kind by extension, image sniffing, OpenGraph and autoload.

use url::Url;

use crate::casemap::CaseMapping;
use crate::config::{MediaConfig, NetworkConfig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Page,
}

/// The kind from the path extension (case-insensitive; the query is ignored).
pub fn classify(url: &Url) -> MediaKind {
    let ext = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg") => MediaKind::Image,
        Some("mp4" | "webm" | "mov" | "m4v" | "mkv" | "ogv") => MediaKind::Video,
        _ => MediaKind::Page,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Ico,
    Svg,
    Tiff,
}

/// Magic bytes first, then the content type.
pub fn image_format(content_type: Option<&str>, bytes: &[u8]) -> Option<ImageKind> {
    sniff(bytes).or_else(|| {
        let mime = content_type?.split(';').next()?.trim().to_ascii_lowercase();
        Some(match mime.as_str() {
            "image/png" => ImageKind::Png,
            "image/jpeg" | "image/jpg" | "image/pjpeg" => ImageKind::Jpeg,
            "image/gif" => ImageKind::Gif,
            "image/webp" => ImageKind::Webp,
            "image/bmp" | "image/x-ms-bmp" => ImageKind::Bmp,
            "image/x-icon" | "image/vnd.microsoft.icon" => ImageKind::Ico,
            "image/svg+xml" => ImageKind::Svg,
            "image/tiff" => ImageKind::Tiff,
            _ => return None,
        })
    })
}

fn sniff(bytes: &[u8]) -> Option<ImageKind> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => ImageKind::Png,
        [0xff, 0xd8, 0xff, ..] => ImageKind::Jpeg,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => ImageKind::Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ImageKind::Webp,
        [b'B', b'M', ..] => ImageKind::Bmp,
        [0, 0, 1, 0, ..] => ImageKind::Ico,
        [b'I', b'I', b'*', 0, ..] | [b'M', b'M', 0, b'*', ..] => ImageKind::Tiff,
        _ => {
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
            let head = head.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
            if head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg")) {
                ImageKind::Svg
            } else {
                return None;
            }
        }
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenGraph {
    pub title: Option<String>,
    pub site_name: Option<String>,
    pub image: Option<Url>,
    pub video: Option<Url>,
}

/// OpenGraph/Twitter card metadata; `<title>` is the title fallback. Relative URLs resolve against `base`.
pub fn parse_opengraph(html: &str, base: &Url) -> OpenGraph {
    let mut og = OpenGraph::default();
    let Ok(dom) = tl::parse(html, tl::ParserOptions::default()) else {
        return og;
    };
    let parser = dom.parser();
    let mut twitter_image = None;
    let mut page_title = None;
    let link = |value: &str| base.join(value).ok().filter(|url| matches!(url.scheme(), "http" | "https"));
    for tag in dom.nodes().iter().filter_map(tl::Node::as_tag) {
        let name = tag.name().as_utf8_str();
        if name.eq_ignore_ascii_case("title") {
            if page_title.is_none() {
                let text = decode_entities(&tag.inner_text(parser));
                page_title = Some(text.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty());
            }
            continue;
        }
        if !name.eq_ignore_ascii_case("meta") {
            continue;
        }
        let attrs = tag.attributes();
        let attr = |key: &'static str| attrs.get(key).flatten().map(|v| v.as_utf8_str());
        let (Some(key), Some(content)) = (attr("property").or_else(|| attr("name")), attr("content")) else {
            continue;
        };
        let content = decode_entities(content.trim());
        if content.is_empty() {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "og:title" if og.title.is_none() => og.title = Some(content),
            "og:site_name" if og.site_name.is_none() => og.site_name = Some(content),
            "og:image" | "og:image:url" if og.image.is_none() => og.image = link(&content),
            "og:video" | "og:video:url" if og.video.is_none() => og.video = link(&content),
            "twitter:image" if twitter_image.is_none() => twitter_image = link(&content),
            _ => {}
        }
    }
    og.title = og.title.or(page_title);
    og.image = og.image.or(twitter_image);
    og
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest[1..].find(';').filter(|&end| end <= 10).and_then(|end| {
            let entity = &rest[1..end + 1];
            let c = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                _ => {
                    let num = entity.strip_prefix('#')?;
                    let code = match num.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 2))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// True when `host` is an autoload host (exact or a subdomain of an entry) or `channel` is an
/// autoload channel of the network.
pub fn autoload(cfg: &MediaConfig, network: &NetworkConfig, channel: Option<&str>, host: &str) -> bool {
    let host = host.trim_end_matches('.');
    let host_match = cfg.autoload_hosts.iter().any(|entry| {
        let entry = entry.trim().trim_end_matches('.');
        if entry.is_empty() || host.len() < entry.len() {
            return false;
        }
        let (head, tail) = host.split_at(host.len() - entry.len());
        tail.eq_ignore_ascii_case(entry) && (head.is_empty() || head.ends_with('.'))
    });
    host_match
        || channel.is_some_and(|channel| {
            network.autoload_channels.iter().any(|c| CaseMapping::Rfc1459.eq(c, channel))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn classifies() {
        assert_eq!(classify(&url("https://x/a.PNG?x=1")), MediaKind::Image);
        assert_eq!(classify(&url("https://x/dir/v.webm")), MediaKind::Video);
        assert_eq!(classify(&url("https://x/page")), MediaKind::Page);
        assert_eq!(classify(&url("https://x.png/")), MediaKind::Page);
    }

    #[test]
    fn sniffs_images() {
        assert_eq!(image_format(Some("image/jpeg"), b"\x89PNG\r\n\x1a\nrest"), Some(ImageKind::Png));
        assert_eq!(image_format(None, b"RIFF\0\0\0\0WEBPVP8"), Some(ImageKind::Webp));
        assert_eq!(image_format(None, b"GIF89a.."), Some(ImageKind::Gif));
        assert_eq!(image_format(None, b"<?xml version=\"1.0\"?>\n<svg xmlns=\"\">"), Some(ImageKind::Svg));
        assert_eq!(image_format(Some("image/webp; q=1"), b"????"), Some(ImageKind::Webp));
        assert_eq!(image_format(Some("text/html"), b"<html>"), None);
    }

    #[test]
    fn opengraph() {
        let html = r#"<!doctype html><html><head>
            <title> Fallback
              title </title>
            <meta property="og:site_name" content="Tom &amp; Jerry">
            <meta name="twitter:image" content="https://cdn.test/t.png">
            <meta property="og:image" content="/img/p.jpg?a=1&amp;b=2">
            <meta property="og:video:url" content="v.mp4">
        </head><body></body></html>"#;
        let og = parse_opengraph(html, &url("https://site.test/watch/page?id=3"));
        assert_eq!(
            og,
            OpenGraph {
                title: Some("Fallback title".into()),
                site_name: Some("Tom & Jerry".into()),
                image: Some(url("https://site.test/img/p.jpg?a=1&b=2")),
                video: Some(url("https://site.test/watch/v.mp4")),
            }
        );
        let og = parse_opengraph(r#"<meta property="og:title" content="T"><meta name="twitter:image" content="//c.test/i.png">"#, &url("https://a.test/"));
        assert_eq!(og.title.as_deref(), Some("T"));
        assert_eq!(og.image, Some(url("https://c.test/i.png")));
    }

    #[test]
    fn autoload_rules() {
        let cfg = MediaConfig { autoload_hosts: vec!["imgur.com".into()], ..MediaConfig::default() };
        let net = NetworkConfig { autoload_channels: vec!["#Pics[1]".into()], ..NetworkConfig::default() };
        assert!(autoload(&cfg, &net, None, "i.imgur.com"));
        assert!(autoload(&cfg, &net, None, "IMGUR.com"));
        assert!(!autoload(&cfg, &net, None, "notimgur.com"));
        assert!(autoload(&cfg, &net, Some("#pics{1}"), "x.test"));
        assert!(!autoload(&cfg, &net, Some("#other"), "x.test"));
    }
}
