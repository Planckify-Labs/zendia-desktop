// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! DASH manifests (MPD): the representations of each adaptation set and the addresses of their init and media
//! segments, from `SegmentTemplate` (with a number or a timeline), `SegmentList`, or a single `BaseURL` file.

use quick_xml::Reader;
use quick_xml::events::Event;
use url::Url;

#[derive(Clone, Debug, Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

fn local(name: &[u8]) -> String {
    let s = String::from_utf8_lossy(name);
    s.rsplit(':').next().unwrap_or(&s).to_string()
}

fn tree(xml: &str) -> Result<Node, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut stack = vec![Node::default()];
    loop {
        match reader
            .read_event()
            .map_err(|e| format!("the manifest is not XML: {e}"))?
        {
            Event::Start(e) | Event::Empty(e) if stack.len() > 64 => {
                let _ = e;
                return Err("the manifest is nested too deeply".into());
            }
            Event::Start(e) => {
                let mut n = Node {
                    name: local(e.name().as_ref()),
                    ..Node::default()
                };
                for a in e.attributes().flatten() {
                    n.attrs
                        .push((local(a.key.as_ref()), String::from_utf8_lossy(&a.value).into_owned()));
                }
                stack.push(n);
            }
            Event::Empty(e) => {
                let mut n = Node {
                    name: local(e.name().as_ref()),
                    ..Node::default()
                };
                for a in e.attributes().flatten() {
                    n.attrs
                        .push((local(a.key.as_ref()), String::from_utf8_lossy(&a.value).into_owned()));
                }
                stack.last_mut().expect("root").children.push(n);
            }
            Event::Text(t) => {
                if let Some(n) = stack.last_mut() {
                    n.text.push_str(&String::from_utf8_lossy(t.as_ref()));
                }
            }
            Event::End(_) => {
                let n = stack.pop().expect("open");
                stack.last_mut().ok_or("unbalanced manifest")?.children.push(n);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    stack
        .pop()
        .and_then(|root| root.children.into_iter().find(|c| c.name == "MPD"))
        .ok_or_else(|| "no MPD element".into())
}

/// `PT1H2M3.5S` in seconds.
pub fn iso_duration(s: &str) -> Option<f64> {
    let t = s
        .strip_prefix("PT")
        .or_else(|| s.strip_prefix('P').map(|r| r.split('T').next_back().unwrap_or(r)))?;
    let mut total = 0.0;
    let mut num = String::new();
    for c in t.chars() {
        match c {
            'H' => total += num.parse::<f64>().ok()? * 3600.0,
            'M' => total += num.parse::<f64>().ok()? * 60.0,
            'S' => total += num.parse::<f64>().ok()?,
            _ => {
                num.push(c);
                continue;
            }
        }
        num.clear();
    }
    Some(total)
}

/// A representation: one quality of one stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Representation {
    pub id: String,
    pub content_type: String,
    pub mime_type: Option<String>,
    pub codecs: Option<String>,
    pub bandwidth: u64,
    pub height: Option<u32>,
    pub language: Option<String>,
    /// The init segment, when there is one.
    pub init: Option<Url>,
    /// Media segments in order; one entry for a single-file representation.
    pub segments: Vec<Url>,
}

/// Fills a `SegmentTemplate` address.
pub fn fill_template(template: &str, id: &str, number: u64, time: u64, bandwidth: u64) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let Some(end) = after.find('$') else {
            out.push_str(&rest[at..]);
            return out;
        };
        let token = &after[..end];
        let (name, fmt) = token.split_once('%').unwrap_or((token, ""));
        let width: usize = fmt.trim_start_matches('0').trim_end_matches('d').parse().unwrap_or(0);
        let value = match name {
            "" => "$".to_string(),
            "RepresentationID" => id.to_string(),
            "Number" => format!("{number:0width$}"),
            "Time" => format!("{time:0width$}"),
            "Bandwidth" => format!("{bandwidth:0width$}"),
            _ => format!("${token}$"),
        };
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The most segments one representation may list.
pub const MAX_SEGMENTS: usize = 200_000;

fn base_of(node: &Node, parent: &Url) -> Url {
    node.child("BaseURL")
        .and_then(|b| parent.join(b.text.trim()).ok())
        .unwrap_or_else(|| parent.clone())
}

/// Reads a manifest fetched from `url`.
pub fn parse(xml: &str, url: &Url) -> Result<Vec<Representation>, String> {
    let mpd = tree(xml)?;
    if mpd.attr("type") == Some("dynamic") {
        return Err("a live DASH stream (dynamic manifest); yt-dlp records it".into());
    }
    let total = mpd.attr("mediaPresentationDuration").and_then(iso_duration);
    let mpd_base = base_of(&mpd, url);
    let mut out = Vec::new();
    for period in mpd.all("Period") {
        let period_base = base_of(period, &mpd_base);
        let period_len = period.attr("duration").and_then(iso_duration).or(total);
        for set in period.all("AdaptationSet") {
            let set_base = base_of(set, &period_base);
            for rep in set.all("Representation") {
                let rep_base = base_of(rep, &set_base);
                let id = rep.attr("id").unwrap_or("").to_string();
                let bandwidth = rep.attr("bandwidth").and_then(|b| b.parse().ok()).unwrap_or(0);
                let mime = rep.attr("mimeType").or(set.attr("mimeType")).map(str::to_string);
                let content_type = set
                    .attr("contentType")
                    .map(str::to_string)
                    .or_else(|| mime.as_deref().and_then(|m| m.split('/').next()).map(str::to_string))
                    .unwrap_or_default();
                let template = rep.child("SegmentTemplate").or(set.child("SegmentTemplate"));
                let (init, segments) = if let Some(t) = template {
                    let timescale: f64 = t.attr("timescale").and_then(|v| v.parse().ok()).unwrap_or(1.0);
                    let start: u64 = t.attr("startNumber").and_then(|v| v.parse().ok()).unwrap_or(1);
                    let media = t.attr("media").ok_or("a segment template without media")?;
                    let init = t
                        .attr("initialization")
                        .map(|i| rep_base.join(&fill_template(i, &id, start, 0, bandwidth)))
                        .transpose()
                        .map_err(|e| e.to_string())?;
                    let mut segs = Vec::new();
                    if let Some(timeline) = t.child("SegmentTimeline") {
                        let mut time = 0u64;
                        let mut number = start;
                        for s in timeline.all("S") {
                            if let Some(t0) = s.attr("t").and_then(|v| v.parse().ok()) {
                                time = t0;
                            }
                            let d: u64 = s
                                .attr("d")
                                .and_then(|v| v.parse().ok())
                                .ok_or("a timeline entry without a length")?;
                            let repeat: i64 = s.attr("r").and_then(|v| v.parse().ok()).unwrap_or(0);
                            for _ in 0..=repeat.max(0) {
                                if segs.len() >= MAX_SEGMENTS {
                                    return Err("too many segments".into());
                                }
                                segs.push(
                                    rep_base
                                        .join(&fill_template(media, &id, number, time, bandwidth))
                                        .map_err(|e| e.to_string())?,
                                );
                                time += d;
                                number += 1;
                            }
                        }
                    } else {
                        let d: f64 = t
                            .attr("duration")
                            .and_then(|v| v.parse().ok())
                            .ok_or("a segment template without a length")?;
                        let len = period_len.ok_or("no presentation length to count segments")?;
                        let count = (len / (d / timescale)).ceil() as usize;
                        if count > MAX_SEGMENTS {
                            return Err("too many segments".into());
                        }
                        for i in 0..count as u64 {
                            segs.push(
                                rep_base
                                    .join(&fill_template(media, &id, start + i, (i as f64 * d) as u64, bandwidth))
                                    .map_err(|e| e.to_string())?,
                            );
                        }
                    }
                    (init, segs)
                } else if let Some(list) = rep.child("SegmentList").or(set.child("SegmentList")) {
                    let init = list
                        .child("Initialization")
                        .and_then(|i| i.attr("sourceURL"))
                        .map(|s| rep_base.join(s))
                        .transpose()
                        .map_err(|e| e.to_string())?;
                    let segs = list
                        .all("SegmentURL")
                        .filter_map(|s| s.attr("media"))
                        .map(|m| rep_base.join(m).map_err(|e| e.to_string()))
                        .collect::<Result<Vec<_>, _>>()?;
                    (init, segs)
                } else {
                    // One file (SegmentBase): the whole BaseURL.
                    (None, vec![rep_base.clone()])
                };
                out.push(Representation {
                    id,
                    content_type,
                    mime_type: mime,
                    codecs: rep.attr("codecs").or(set.attr("codecs")).map(str::to_string),
                    bandwidth,
                    height: rep.attr("height").and_then(|h| h.parse().ok()),
                    language: set.attr("lang").map(str::to_string),
                    init,
                    segments,
                });
            }
        }
    }
    if out.is_empty() {
        return Err("the manifest has no representations".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_timelines_lists_and_single_files() {
        let mpd = r#"<?xml version="1.0"?>
        <MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT0H0M10.0S">
          <BaseURL>https://cdn.example/v/</BaseURL>
          <Period>
            <AdaptationSet contentType="video" mimeType="video/mp4">
              <SegmentTemplate timescale="1000" duration="4000" startNumber="1" media="$RepresentationID$/seg-$Number%05d$.m4s" initialization="$RepresentationID$/init.mp4"/>
              <Representation id="v1080" bandwidth="4000000" height="1080" codecs="avc1.640028"/>
            </AdaptationSet>
            <AdaptationSet contentType="audio" lang="en" mimeType="audio/mp4">
              <Representation id="a1" bandwidth="128000">
                <SegmentTemplate timescale="48000" media="a/$Time$.m4s" initialization="a/init.mp4">
                  <SegmentTimeline><S t="0" d="96000" r="2"/><S d="48000"/></SegmentTimeline>
                </SegmentTemplate>
              </Representation>
            </AdaptationSet>
            <AdaptationSet mimeType="audio/mp4" lang="de">
              <Representation id="a2" bandwidth="64000"><SegmentList><Initialization sourceURL="de/i.mp4"/><SegmentURL media="de/1.m4s"/><SegmentURL media="de/2.m4s"/></SegmentList></Representation>
            </AdaptationSet>
            <AdaptationSet mimeType="text/vtt"><Representation id="s" bandwidth="1"><BaseURL>subs/en.vtt</BaseURL></Representation></AdaptationSet>
          </Period>
        </MPD>"#;
        let reps = parse(mpd, &Url::parse("https://origin.example/m.mpd").unwrap()).unwrap();
        assert_eq!(reps.len(), 4);
        let v = &reps[0];
        assert_eq!(
            (v.content_type.as_str(), v.height, v.segments.len()),
            ("video", Some(1080), 3)
        );
        assert_eq!(
            v.init.as_ref().unwrap().as_str(),
            "https://cdn.example/v/v1080/init.mp4"
        );
        assert_eq!(v.segments[2].as_str(), "https://cdn.example/v/v1080/seg-00003.m4s");
        let a = &reps[1];
        let times: Vec<&str> = a.segments.iter().map(|u| u.path()).collect();
        assert_eq!(
            times,
            ["/v/a/0.m4s", "/v/a/96000.m4s", "/v/a/192000.m4s", "/v/a/288000.m4s"]
        );
        assert_eq!(reps[2].segments.len(), 2);
        assert_eq!(reps[2].language.as_deref(), Some("de"));
        assert_eq!(reps[3].segments[0].as_str(), "https://cdn.example/v/subs/en.vtt");
        assert!(
            parse(
                r#"<MPD type="dynamic"><Period/></MPD>"#,
                &Url::parse("https://x/").unwrap()
            )
            .is_err()
        );
        assert_eq!(iso_duration("PT1H2M3.5S"), Some(3723.5));
    }
}
