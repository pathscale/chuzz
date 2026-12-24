//! Speculative preload scan of a document's scripts.
//!
//! Parser-blocking scripts are fetched one at a time when the parser reaches
//! them; started together as soon as the HTML arrives, their network time
//! overlaps (the preload scanner every browser has). Listed: the page's own
//! `modulepreload` and `preload as=script` hints, and the external classic
//! and module scripts that will run: not inside comments, `<noscript>` or
//! `<template>`, not `nomodule`, and not of a non-JavaScript type.

use url::Url;

/// Most scripts one document preloads.
const MAX_PRELOADS: usize = 32;

/// Script preload hints and external scripts, in document order. URLs
/// resolve against the document URL, or against the first `<base href>` once
/// the scan has passed it, as the parser resolves them at each script.
pub(crate) fn script_urls(html: &str, document: &Url) -> Vec<Url> {
    let bytes = html.as_bytes();
    let mut urls: Vec<Url> = Vec::new();
    let mut base = document.clone();
    let mut base_set = false;
    let mut at = 0;
    while let Some(offset) = find(bytes, at, b"<") {
        let start = at + offset;
        let rest = &bytes[start..];
        if rest.starts_with(b"<!--") {
            at = skip_past(bytes, start + 4, b"-->");
            continue;
        }
        let Some((name, attributes, after)) = open_tag(bytes, start) else {
            at = start + 1;
            continue;
        };
        at = after;
        match name.as_str() {
            "base" => {
                if !base_set && let Some(href) = attribute(&attributes, "href") {
                    base_set = true;
                    match document.join(href.trim()) {
                        Ok(url) => base = url,
                        // An unusable base: stop rather than guess.
                        Err(_) => break,
                    }
                }
            }
            "link" => {
                // Explicit hints: `rel=modulepreload`, and `rel=preload as=script`.
                let rel = attribute(&attributes, "rel")
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let hinted = rel
                    .split_ascii_whitespace()
                    .any(|token| token == "modulepreload")
                    || (rel.split_ascii_whitespace().any(|token| token == "preload")
                        && attribute(&attributes, "as")
                            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("script")));
                if hinted
                    && let Some(href) = attribute(&attributes, "href")
                    && let Ok(url) = base.join(href.trim())
                    && matches!(url.scheme(), "http" | "https")
                    && !urls.contains(&url)
                {
                    urls.push(url);
                    if urls.len() == MAX_PRELOADS {
                        break;
                    }
                }
            }
            "noscript" | "template" | "textarea" | "title" | "style" | "xmp" => {
                at = skip_element(bytes, at, &name);
            }
            "script" => {
                let runs = script_type_runs(attribute(&attributes, "type"))
                    && attribute(&attributes, "nomodule").is_none();
                if runs
                    && let Some(src) = attribute(&attributes, "src")
                    && let Ok(url) = base.join(src.trim())
                    && matches!(url.scheme(), "http" | "https")
                    && !urls.contains(&url)
                {
                    urls.push(url);
                    if urls.len() == MAX_PRELOADS {
                        break;
                    }
                }
                at = skip_element(bytes, at, "script");
            }
            _ => {}
        }
    }
    urls
}

/// Classic JavaScript types, and `module`.
fn script_type_runs(kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return true };
    let kind = kind.trim().to_ascii_lowercase();
    kind.is_empty()
        || kind == "module"
        || matches!(
            kind.as_str(),
            "text/javascript"
                | "application/javascript"
                | "application/ecmascript"
                | "text/ecmascript"
                | "application/x-javascript"
                | "text/jscript"
        )
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Case-insensitive search for an ASCII needle.
fn find_ignore_case(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

fn skip_past(bytes: &[u8], from: usize, needle: &[u8]) -> usize {
    find(bytes, from, needle).map_or(bytes.len(), |offset| from + offset + needle.len())
}

/// Past the element's end tag (raw text elements have no nested markup).
fn skip_element(bytes: &[u8], from: usize, name: &str) -> usize {
    let close = format!("</{name}");
    find_ignore_case(bytes, from, close.as_bytes())
        .map_or(bytes.len(), |offset| skip_past(bytes, from + offset, b">"))
}

type OpenTag = (String, Vec<(String, String)>, usize);

/// A start tag at `start` (`<name attributes>`): lowercase name, raw
/// attributes and the position after `>`.
fn open_tag(bytes: &[u8], start: usize) -> Option<OpenTag> {
    let mut at = start + 1;
    let name_start = at;
    while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
        at += 1;
    }
    if at == name_start || !bytes[name_start].is_ascii_alphabetic() {
        return None;
    }
    let name = String::from_utf8_lossy(&bytes[name_start..at]).to_ascii_lowercase();
    let mut attributes = Vec::new();
    loop {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b'/') {
            at += 1;
        }
        if at >= bytes.len() {
            return None;
        }
        if bytes[at] == b'>' {
            return Some((name, attributes, at + 1));
        }
        let key_start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && !matches!(bytes[at], b'=' | b'>' | b'/')
        {
            at += 1;
        }
        let key = String::from_utf8_lossy(&bytes[key_start..at]).to_ascii_lowercase();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let mut value = String::new();
        if at < bytes.len() && bytes[at] == b'=' {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            if at < bytes.len() && matches!(bytes[at], b'"' | b'\'') {
                let quote = bytes[at];
                let value_start = at + 1;
                let end = find(bytes, value_start, &[quote])? + value_start;
                value = decode_entities(&String::from_utf8_lossy(&bytes[value_start..end]));
                at = end + 1;
            } else {
                let value_start = at;
                while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>' {
                    at += 1;
                }
                value = decode_entities(&String::from_utf8_lossy(&bytes[value_start..at]));
            }
        }
        if !key.is_empty() && !attributes.iter().any(|(existing, _)| *existing == key) {
            attributes.push((key, value));
        }
    }
}

fn attribute<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// The character references that appear in URLs (`&amp;` and friends); a
/// URL with any other reference is left as written, and then simply misses
/// the preload.
fn decode_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    value
        .replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}
