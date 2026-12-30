//! Which video a link points to: a YouTube, TikTok or Instagram address, as copied from the site
//! or shared from a phone, becomes the short id a reference is saved under.

/// The saved id of a link or an id: `yt:<11 characters>`, `tt:<video>` or `ig:<video>`.
pub fn extract_ref_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("yt:")
        && is_yt_id(rest)
    {
        return Some(format!("yt:{rest}"));
    }
    if is_yt_id(trimmed) {
        return Some(format!("yt:{trimmed}"));
    }
    if let Some(rest) = trimmed.strip_prefix("tt:")
        && is_tiktok_id(rest)
    {
        return Some(trimmed.to_string());
    }
    if trimmed.strip_prefix("ig:").is_some_and(is_instagram_id) {
        return Some(trimmed.to_string());
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        if let Some(video) = tiktok_video(&host, parsed.path()) {
            return Some(format!("tt:{video}"));
        }
        if let Some(video) = instagram_video(&host, parsed.path()) {
            return Some(format!("ig:{video}"));
        }
        if host.contains("youtu.be") {
            if let Some(seg) = parsed.path_segments().and_then(|mut s| s.next())
                && is_yt_id(seg)
            {
                return Some(format!("yt:{seg}"));
            }
        } else if host.contains("youtube.com") {
            for (k, v) in parsed.query_pairs() {
                if k == "v" && is_yt_id(&v) {
                    return Some(format!("yt:{v}"));
                }
            }
            let segs: Vec<&str> = parsed
                .path_segments()
                .map(|s| s.collect())
                .unwrap_or_default();
            if segs.len() >= 2 && matches!(segs[0], "shorts" | "embed") && is_yt_id(segs[1]) {
                return Some(format!("yt:{}", segs[1]));
            }
        }
    }
    None
}

/// A TikTok video's number, or the letters of the short link a phone shares.
fn is_tiktok_id(s: &str) -> bool {
    (6..=24).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The video of a TikTok address: `/@name/video/<number>`, or a shared `vm.tiktok.com/<letters>`,
/// `vt.tiktok.com/<letters>` or `/t/<letters>`.
fn tiktok_video(host: &str, path: &str) -> Option<String> {
    let site = host.strip_suffix("tiktok.com")?;
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let video = match (site, parts.as_slice()) {
        ("vm." | "vt.", [short, ..]) => short,
        ("" | "www." | "m.", ["t", short, ..]) => short,
        ("" | "www." | "m.", [name, "video", number, ..]) if name.starts_with('@') => number,
        _ => return None,
    };
    is_tiktok_id(video).then(|| video.to_string())
}

fn is_instagram_id(s: &str) -> bool {
    (5..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The video of an Instagram address: `/reel/<id>`, `/reels/<id>`, `/p/<id>` or `/tv/<id>`, with or
/// without the account's name before it.
fn instagram_video(host: &str, path: &str) -> Option<String> {
    if !matches!(
        host,
        "instagram.com" | "www.instagram.com" | "m.instagram.com"
    ) {
        return None;
    }
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let video = match parts.as_slice() {
        ["reel" | "reels" | "p" | "tv", video] => video,
        [_, "reel" | "reels" | "p" | "tv", video] => video,
        _ => return None,
    };
    is_instagram_id(video).then(|| video.to_string())
}

pub(crate) fn is_yt_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tiktok_or_instagram_link_is_a_reference_as_shared_or_as_copied() {
        let id = |link: &str| extract_ref_id(link);
        for link in [
            "https://www.tiktok.com/@someone/video/7715553333339000103?is_from_webapp=1&lang=en",
            "https://m.tiktok.com/@someone/video/7715553333339000103",
            "tt:7715553333339000103",
        ] {
            assert_eq!(
                id(link).as_deref(),
                Some("tt:7715553333339000103"),
                "{link}"
            );
        }
        for link in [
            "https://vm.tiktok.com/ZTabc12de/",
            "https://vt.tiktok.com/ZTabc12de",
            "https://www.tiktok.com/t/ZTabc12de/",
        ] {
            assert_eq!(id(link).as_deref(), Some("tt:ZTabc12de"), "{link}");
        }
        for link in [
            "https://www.instagram.com/reel/Dh_Y7c-uDn9/?igsh=abc123",
            "https://www.instagram.com/someone/reel/Dh_Y7c-uDn9/",
            "https://instagram.com/p/Dh_Y7c-uDn9",
            "ig:Dh_Y7c-uDn9",
        ] {
            assert_eq!(id(link).as_deref(), Some("ig:Dh_Y7c-uDn9"), "{link}");
        }
        for link in [
            "https://www.instagram.com/someone/",
            "https://www.instagram.com/reels/audio/123456789/",
            "https://www.tiktok.com/@someone",
            "https://www.tiktok.com/discover/clone-effect",
            "https://nottiktok.com/@a/video/7715553333339000103",
        ] {
            assert_eq!(id(link), None, "{link}");
        }
    }
}
