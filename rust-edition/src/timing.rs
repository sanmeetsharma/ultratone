use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Clone, Default)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    prefix_end: Vec<f64>,
    cues: Vec<Line>,
    pub credits: Vec<Credit>,
}

#[derive(Clone)]
pub struct Credit {
    pub label: String,
    pub url: Option<String>,
}

impl Lyrics {
    pub(crate) fn new(mut lines: Vec<Line>) -> Self {
        lines.retain(|line| !line.words.is_empty());
        lines.sort_by(|a, b| a.words[0].start.total_cmp(&b.words[0].start));
        let mut end: f64 = 0.0;
        let prefix_end = lines
            .iter()
            .map(|line| {
                for word in &line.words {
                    end = end.max(word.end);
                }
                end
            })
            .collect();
        Self {
            lines,
            prefix_end,
            cues: Vec::new(),
            credits: Vec::new(),
        }
    }

    pub(crate) fn set_raw_cues(&mut self, cues: Vec<(f64, f64, String)>, duration: f64) {
        self.cues = finish_cues(cues, duration);
    }

    pub(crate) fn cues_only(
        cues: Vec<(f64, f64, String)>,
        duration: f64,
        credits: Vec<Credit>,
    ) -> Self {
        let mut lyrics = Self::default();
        lyrics.cues = finish_cues(cues, duration);
        lyrics.credits = credits;
        lyrics
    }

    pub(crate) fn with_word_lines(
        lines: Vec<Line>,
        cues: Vec<(f64, f64, String)>,
        duration: f64,
        credits: Vec<Credit>,
    ) -> Self {
        let mut lyrics = Self::new(lines);
        if !cues.is_empty() {
            lyrics.set_raw_cues(cues, duration);
        }
        lyrics.credits = credits;
        lyrics
    }

    pub(crate) fn timeline_lines(&self) -> Vec<TimelineLine<'_>> {
        let mut lines: Vec<TimelineLine<'_>> = self
            .lines
            .iter()
            .filter(|line| !line.words.is_empty())
            .map(|line| TimelineLine {
                line,
                estimated: false,
            })
            .chain(
                self.cues
                    .iter()
                    .filter(|line| !line.words.is_empty())
                    .map(|line| TimelineLine {
                        line,
                        estimated: true,
                    }),
            )
            .collect();
        lines.sort_by(|a, b| a.line.words[0].start.total_cmp(&b.line.words[0].start));
        lines
    }

    pub fn has_lines(&self) -> bool {
        !self.lines.is_empty() || !self.cues.is_empty()
    }

    pub fn line_at(&self, time: f64) -> Option<&str> {
        self.cue_at(time).map(|line| line.text.as_str())
    }

    fn cue_at(&self, time: f64) -> Option<&Line> {
        let i = self
            .cues
            .partition_point(|line| line.words[0].start <= time)
            .checked_sub(1)?;
        let line = &self.cues[i];
        (time < line.words.last()?.end).then_some(line)
    }

    pub fn estimated_at(&self, time: f64) -> Option<(&Line, usize, f32)> {
        let line = self.cue_at(time)?;
        let index = line
            .words
            .partition_point(|word| word.start <= time)
            .checked_sub(1)?;
        let word = &line.words[index];
        Some((
            line,
            index,
            ((time - word.start) / (word.end - word.start)) as f32,
        ))
    }

    pub fn active(&self, seconds: f64) -> Option<(&Line, usize, f32)> {
        let n = self
            .lines
            .partition_point(|line| line.words[0].start <= seconds);
        let first = self.prefix_end[..n].partition_point(|end| *end <= seconds);
        self.lines[first..n].iter().rev().find_map(|line| {
            let words = &line.words;
            let n = words.partition_point(|word| word.start <= seconds);
            let index = n.checked_sub(1)?;
            let word = &words[index];
            (seconds < word.end).then(|| {
                (
                    line,
                    index,
                    ((seconds - word.start) / (word.end - word.start)) as f32,
                )
            })
        })
    }

    #[cfg(test)]
    pub fn display(&self, seconds: f64) -> Option<(&Line, usize, f32)> {
        self.active(seconds).or_else(|| {
            // Keep the resting pose through brief gaps. The entrance of every next word
            // still starts at its provider timestamp, including after a seek.
            let n = self
                .lines
                .partition_point(|line| line.words[0].start <= seconds);
            let line = self.lines.get(n.checked_sub(1)?)?;
            let i = line
                .words
                .partition_point(|word| word.start <= seconds)
                .checked_sub(1)?;
            (seconds - line.words[i].end < 0.32).then_some((line, i, 1.0))
        })
    }

    pub fn record_at(&self, seconds: f64) -> Option<RecordLyric<'_>> {
        const FADE_SECONDS: f64 = 1.5;
        let smooth_fade = |since: f64| -> Option<f32> {
            if since < 0.0 {
                return Some(1.0);
            }
            if since >= FADE_SECONDS {
                return None;
            }
            let u = (since / FADE_SECONDS).clamp(0.0, 1.0) as f32;
            Some(1.0 - u * u * (3.0 - 2.0 * u))
        };

        if let Some((line, word, phase)) = self.active(seconds) {
            return Some(RecordLyric {
                line,
                word,
                phase,
                estimated: false,
                fade: 1.0,
            });
        }
        if let Some((line, word, phase)) = self.estimated_at(seconds) {
            return Some(RecordLyric {
                line,
                word,
                phase,
                estimated: true,
                fade: 1.0,
            });
        }

        let word_cand = self
            .lines
            .partition_point(|line| line.words[0].start <= seconds)
            .checked_sub(1)
            .and_then(|li| {
                let line = self.lines.get(li)?;
                let i = line
                    .words
                    .partition_point(|w| w.start <= seconds)
                    .checked_sub(1)?;
                Some((line, i, line.words[i].end, false, 0.32))
            });
        let cue_cand = self
            .cues
            .partition_point(|line| line.words[0].start <= seconds)
            .checked_sub(1)
            .and_then(|ci| {
                let line = self.cues.get(ci)?;
                let last = line.words.len().checked_sub(1)?;
                Some((line, last, line.words[last].end, true, 0.0))
            });

        let picked = match (word_cand, cue_cand) {
            (Some(w), Some(c)) => {
                if w.0.words[0].start >= c.0.words[0].start {
                    w
                } else {
                    c
                }
            }
            (Some(w), None) => w,
            (None, Some(c)) => c,
            (None, None) => return None,
        };
        let (line, word, end, estimated, hold) = picked;
        let fade = smooth_fade(seconds - end - hold)?;
        Some(RecordLyric {
            line,
            word,
            phase: 1.0,
            estimated,
            fade,
        })
    }

    pub fn timeline_at(&self, seconds: f64) -> Option<Timeline<'_>> {
        const CONTINUOUS_GAP_MAX: f64 = 5.5;
        const FADE_HOLD_SECONDS: f64 = 1.2;
        const FADE_OUT_SECONDS: f64 = 1.5;

        let lines = self.timeline_lines();
        if lines.is_empty() {
            return None;
        }

        let smoothstep = |t: f64| {
            let x = t.clamp(0.0, 1.0) as f32;
            x * x * (3.0 - 2.0 * x)
        };

        let n = lines.partition_point(|entry| entry.line.words[0].start <= seconds);
        if n == 0 {
            let first_start = lines[0].line.words[0].start;
            let lead = first_start - seconds;
            let estimated = lines[0].estimated;
            if lead > 4.0 {
                return Some(Timeline {
                    lines,
                    active_line: 0,
                    active_word: 0,
                    progress: 0.0,
                    focus_line: 0.0,
                    fade: 0.0,
                    instrumental: 1.0,
                    estimated,
                });
            }
            let fade = smoothstep((4.0 - lead) / 1.0);
            return Some(Timeline {
                lines,
                active_line: 0,
                active_word: 0,
                progress: 0.0,
                focus_line: 0.0,
                fade,
                instrumental: 1.0 - fade,
                estimated,
            });
        }

        let idx = n - 1;
        let line = lines[idx].line;
        let line_end = line.words.last().map_or(line.words[0].start, |w| w.end.max(w.start));
        let next_start = lines.get(idx + 1).map(|next| next.line.words[0].start);
        let long_gap_ahead = next_start.is_none_or(|next_at| next_at - line_end > CONTINUOUS_GAP_MAX);

        if long_gap_ahead && seconds > line_end + FADE_HOLD_SECONDS {
            let since_hold = seconds - (line_end + FADE_HOLD_SECONDS);
            let last_word = line.words.len().saturating_sub(1);
            if since_hold < FADE_OUT_SECONDS {
                let u = smoothstep(since_hold / FADE_OUT_SECONDS);
                let estimated = lines[idx].estimated;
                return Some(Timeline {
                    lines,
                    active_line: idx,
                    active_word: last_word,
                    progress: 0.0,
                    focus_line: idx as f32,
                    fade: 1.0 - u,
                    instrumental: u,
                    estimated,
                });
            }
            if let Some(next_at) = next_start.filter(|next| *next - seconds <= 2.6) {
                let lead = next_at - seconds;
                let fade = smoothstep((2.6 - lead) / 0.9);
                let estimated = lines[idx + 1].estimated;
                return Some(Timeline {
                    lines,
                    active_line: idx + 1,
                    active_word: 0,
                    progress: 0.0,
                    focus_line: (idx + 1) as f32,
                    fade,
                    instrumental: 1.0 - fade,
                    estimated,
                });
            }
            let focus_line = if let Some(next_at) = next_start {
                let mid_start = line_end + FADE_HOLD_SECONDS + FADE_OUT_SECONDS;
                let mid_end = (next_at - 2.6).max(mid_start + 0.01);
                idx as f32 + smoothstep((seconds - mid_start) / (mid_end - mid_start))
            } else {
                idx as f32
            };
            let estimated = lines[idx].estimated;
            return Some(Timeline {
                lines,
                active_line: idx,
                active_word: last_word,
                progress: 0.0,
                focus_line,
                fade: 0.0,
                instrumental: 1.0,
                estimated,
            });
        }

        let active_word = line
            .words
            .partition_point(|word| word.start <= seconds)
            .saturating_sub(1);
        let word = &line.words[active_word];
        let progress = if let Some(next_word) = line.words.get(active_word + 1) {
            let span = (next_word.start - word.start).max(0.04);
            let raw = ((seconds - word.start) / span).clamp(0.0, 1.0);
            smoothstep((raw - 0.32) / 0.68)
        } else if !long_gap_ahead {
            if let Some(next_at) = next_start {
                let span = (next_at - word.start).max(0.08);
                let min_wait = word.start + (span * 0.25).min(0.55);
                let move_start = min_wait.max(next_at - 1.65).min(next_at - 0.05);
                let move_span = (next_at - move_start).max(0.05);
                smoothstep((seconds - move_start) / move_span)
            } else {
                0.0
            }
        } else {
            0.0
        };

        let mut focus_line = idx as f32;
        if idx > 0 {
            let prev = lines[idx - 1].line;
            let prev_end = prev.words.last().map_or(prev.words[0].start, |w| w.end.max(w.start));
            let entry_at = line.words[0].start;
            if entry_at - prev_end <= CONTINUOUS_GAP_MAX {
                let dt = seconds - (entry_at - 0.20);
                if dt < 0.40 {
                    focus_line -= 1.0 - smoothstep(dt / 0.40);
                }
            }
        }
        if !long_gap_ahead {
            if let Some(next_at) = next_start {
                if seconds >= next_at - 0.20 {
                    focus_line += smoothstep((seconds - (next_at - 0.20)) / 0.40);
                }
            }
        }

        let estimated = lines[idx].estimated;
        Some(Timeline {
            lines,
            active_line: idx,
            active_word,
            progress,
            focus_line,
            fade: 1.0,
            instrumental: 0.0,
            estimated,
        })
    }
}

pub struct RecordLyric<'a> {
    pub line: &'a Line,
    pub word: usize,
    pub phase: f32,
    pub estimated: bool,
    pub fade: f32,
}

#[derive(Clone, Copy)]
pub struct TimelineLine<'a> {
    pub line: &'a Line,
    pub estimated: bool,
}

pub struct Timeline<'a> {
    pub lines: Vec<TimelineLine<'a>>,
    pub active_line: usize,
    pub active_word: usize,
    pub progress: f32,
    pub focus_line: f32,
    pub fade: f32,
    pub instrumental: f32,
    pub estimated: bool,
}

fn ms_to_seconds(value: &serde_yaml_ng::Value) -> Option<f64> {
    let ms = value
        .as_f64()
        .or_else(|| value.as_u64().map(|v| v as f64))
        .or_else(|| value.as_i64().map(|v| v as f64))?;
    (ms.is_finite() && ms >= 0.0).then_some(ms / 1000.0)
}

fn is_cjk_char(c: char) -> bool {
    let o = c as u32;
    (0x3040..=0x30FF).contains(&o) || (0x3400..=0x9FFF).contains(&o)
}

/// Group timed syllables into whole words following Constelyric's whitespace rules,
/// plus pairing CJK syllables that have no separating whitespace.
pub(crate) fn group_syllables(sylls: Vec<(String, f64, f64)>) -> Vec<Word> {
    let mut cleaned: Vec<(String, f64, f64)> = sylls
        .into_iter()
        .filter(|(txt, t0, _)| !txt.is_empty() && t0.is_finite() && *t0 >= 0.0)
        .map(|(txt, t0, t1)| {
            let safe_end = if t1.is_finite() { t1 } else { t0 };
            (txt, t0, safe_end.max(t0 + 0.05))
        })
        .collect();
    if cleaned.is_empty() {
        return Vec::new();
    }
    cleaned.sort_by(|a, b| a.1.total_cmp(&b.1));

    let mut words = Vec::new();
    let mut cur = String::new();
    let mut cs: Option<f64> = None;
    let mut ce = 0.0_f64;

    for i in 0..cleaned.len() {
        let (ref txt, t0, t1) = cleaned[i];
        if cs.is_none() {
            cs = Some(t0);
        }
        cur.push_str(txt);
        ce = ce.max(t1).max(t0 + 0.05);
        let nxt = cleaned.get(i + 1).map(|n| n.0.as_str());
        let ends_space = txt.chars().last().is_some_and(char::is_whitespace);
        let next_starts_space = nxt.is_none_or(|s| s.chars().next().is_some_and(char::is_whitespace));
        if ends_space || next_starts_space {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                let start = cs.unwrap_or(t0);
                words.push(Word {
                    text: trimmed.to_owned(),
                    start,
                    end: ce.max(start + 0.05),
                });
            }
            cur.clear();
            cs = None;
            ce = 0.0;
        }
    }

    if words.len() == 1
        && cleaned.len() > 2
        && !cleaned
            .iter()
            .any(|(s, _, _)| s.chars().any(char::is_whitespace))
        && cleaned
            .iter()
            .any(|(s, _, _)| s.chars().any(is_cjk_char))
    {
        words.clear();
        for chunk in cleaned.chunks(2) {
            let text: String = chunk.iter().map(|c| c.0.as_str()).collect();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let start = chunk[0].1;
            let end = chunk.last().map_or(start, |c| c.2).max(start + 0.05);
            words.push(Word {
                text: trimmed.to_owned(),
                start,
                end,
            });
        }
    }

    words
}

fn finish(text: String, mut words: Vec<(String, f64, Option<f64>)>, end: Option<f64>) -> Line {
    words.retain(|(text, start, _)| !text.trim().is_empty() && start.is_finite());
    words.sort_by(|a, b| a.1.total_cmp(&b.1));
    let words = words
        .iter()
        .enumerate()
        .map(|(index, (text, start, stop))| {
            let next = words.get(index + 1).map(|word| word.1);
            let stop = stop
                .filter(|time| *time > *start)
                .or_else(|| next.filter(|time| *time > *start))
                .or_else(|| end.filter(|time| *time > *start))
                .unwrap_or(start + 0.55);
            Word {
                text: text.trim().to_owned(),
                start: *start,
                end: stop,
            }
        })
        .collect();
    Line { text, words }
}

pub fn yaml(raw: &str) -> Lyrics {
    yaml_with_duration(raw, 0.0)
}

pub fn yaml_with_duration(raw: &str, duration: f64) -> Lyrics {
    let Ok(doc) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(raw) else {
        return Lyrics::default();
    };
    let Some(entries) = doc.get("lines").and_then(|v| v.as_sequence()) else {
        return Lyrics::default();
    };
    struct ParsedLine {
        text: String,
        line_start: Option<f64>,
        end: Option<f64>,
        words: Vec<(String, f64, Option<f64>)>,
    }
    let parsed: Vec<ParsedLine> = entries
        .iter()
        .take(1800)
        .filter_map(|line| {
            let text = line.get("text")?.as_str()?;
            if text.len() > 1400 {
                return None;
            }
            let line_start = line.get("start_ms").and_then(ms_to_seconds);
            let end = line.get("end_ms").and_then(ms_to_seconds);
            let words: Vec<_> = line
                .get("words")
                .and_then(|v| v.as_sequence())
                .into_iter()
                .flatten()
                .take(220)
                .filter_map(|word| {
                    let word_text = word.get("text")?.as_str()?;
                    if word_text.len() >= 400 {
                        return None;
                    }
                    let start = word.get("start_ms").and_then(ms_to_seconds)?;
                    let word_end = word.get("end_ms").and_then(ms_to_seconds);
                    Some((word_text.to_owned(), start, word_end))
                })
                .collect();
            if line_start.is_none() && words.is_empty() {
                return None;
            }
            Some(ParsedLine {
                text: text.to_owned(),
                line_start,
                end,
                words,
            })
        })
        .collect();
    let line_starts: Vec<Option<f64>> = parsed
        .iter()
        .map(|line| {
            line.line_start
                .or_else(|| line.words.iter().map(|w| w.1).reduce(f64::min))
        })
        .collect();
    let mut cues = Vec::new();
    let lines = parsed
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let next_start = line_starts[i + 1..].iter().flatten().copied().next();
            let fallback_end = item.end.or_else(|| {
                let last_start = item.words.iter().map(|w| w.1).reduce(f64::max)?;
                next_start
                    .filter(|next| *next > last_start)
                    .map(|next| next.min(last_start + 4.0))
            });
            let line = finish(item.text.clone(), item.words, fallback_end);
            if let Some(start) = line_starts[i] {
                let label = if line.words.is_empty() {
                    item.text
                } else {
                    String::new()
                };
                cues.push((start, item.end.unwrap_or(0.0), label));
            }
            line
        })
        .collect();
    let mut lyrics = Lyrics::new(lines);
    lyrics.cues = finish_cues(cues, duration);
    lyrics
}

fn timestamp(stamp: &str) -> Option<f64> {
    let (minutes, seconds) = stamp.split_once(':')?;
    let value = minutes.parse::<u32>().ok()? as f64;
    let seconds = seconds.replace(':', ".").parse::<f64>().ok()?;
    (seconds.is_finite() && (0.0..60.0).contains(&seconds)).then_some(value * 60.0 + seconds)
}

fn line_cues(raw: &str, duration: f64) -> Vec<Line> {
    let mut cues = Vec::new();
    let offset = lrc_offset(raw);
    for line in raw.lines().take(1600) {
        let mut rest = line.trim().trim_start_matches('\u{feff}');
        let mut starts = Vec::new();
        while let Some((stamp, tail)) = rest.strip_prefix('[').and_then(|v| v.split_once(']')) {
            let Some(seconds) = timestamp(stamp) else {
                break;
            };
            starts.push((seconds + offset).max(0.));
            rest = tail.trim_start();
        }
        for start in starts {
            // Enhanced lines use their own word clocks. A blank marker here
            // closes any preceding line-only cue when the next line begins.
            let text = if rest.match_indices('<').any(|(at, _)| {
                rest[at + 1..]
                    .split_once('>')
                    .and_then(|(t, _)| timestamp(t))
                    .is_some()
            }) {
                ""
            } else {
                rest.trim()
            };
            cues.push((start, 0., text.to_owned()));
        }
    }
    finish_cues(cues, duration)
}

fn finish_cues(mut cues: Vec<(f64, f64, String)>, duration: f64) -> Vec<Line> {
    cues.sort_by(|a, b| a.0.total_cmp(&b.0));
    for i in 0..cues.len() {
        let (start, end, _) = &cues[i];
        let next = cues.get(i + 1).map(|next| next.0);
        let boundary = next.or((duration > 0.).then_some(duration));
        cues[i].1 = if end > start {
            boundary.map_or(*end, |at| end.min(at))
        } else {
            boundary.unwrap_or(*start + 6.)
        };
    }
    cues.into_iter()
        .filter_map(|(start, end, text)| {
            if !start.is_finite() || !end.is_finite() || start >= end {
                return None;
            }
            let tokens: Vec<_> = text.split_whitespace().collect();
            if tokens.is_empty() {
                return None;
            }
            let interval = (end - start) / tokens.len() as f64;
            let count = tokens.len();
            let words = tokens
                .into_iter()
                .enumerate()
                .map(|(i, token)| Word {
                    text: token.to_owned(),
                    start: start + interval * i as f64,
                    end: if i + 1 == count {
                        end
                    } else {
                        start + interval * (i + 1) as f64
                    },
                })
                .collect();
            Some(Line { text, words })
        })
        .collect()
}

fn lrc_offset(raw: &str) -> f64 {
    raw.lines()
        .find_map(|line| {
            line.trim_start_matches('\u{feff}')
                .trim()
                .strip_prefix("[offset:")?
                .strip_suffix(']')?
                .trim()
                .parse::<f64>()
                .ok()
        })
        .unwrap_or(0.0)
        / 1000.0
}

pub fn lrc(raw: &str) -> Lyrics {
    lrc_with_duration(raw, 0.0)
}

pub fn lrc_with_duration(raw: &str, duration: f64) -> Lyrics {
    let offset = lrc_offset(raw);
    let mut lines = Vec::new();
    for line in raw.lines().take(1600) {
        let mut rest = line.trim().trim_start_matches('\u{feff}');
        let mut starts = Vec::new();
        while let Some((stamp, tail)) = rest.strip_prefix('[').and_then(|v| v.split_once(']')) {
            let Some(seconds) = timestamp(stamp) else {
                break;
            };
            starts.push((seconds + offset).max(0.0));
            rest = tail.trim_start();
        }
        if starts.is_empty() {
            continue;
        }
        let body = rest;
        let stamps: Vec<_> = body
            .match_indices('<')
            .take(181)
            .filter_map(|(at, _)| {
                let (stamp, _) = body[at + 1..].split_once('>')?;
                let seconds = (timestamp(stamp)? + offset).max(0.0);
                Some((at, at + stamp.len() + 2, seconds))
            })
            .collect();
        let Some(first_word) = stamps.first() else {
            continue;
        };
        let first_tag = starts[0];
        let prefix = &body[..first_word.0];
        for line_start in starts {
            let shift = line_start - first_tag;
            let first_word_time = (first_word.2 + shift).max(0.0);
            let mut label = String::new();
            let mut words = Vec::new();
            if !prefix.trim().is_empty() && line_start < first_word_time {
                label.push_str(prefix);
                let tokens: Vec<_> = prefix.split_whitespace().collect();
                if tokens.len() == 1 {
                    words.push((prefix.to_owned(), line_start, Some(first_word_time)));
                } else {
                    let step = (first_word_time - line_start) / tokens.len() as f64;
                    for (idx, token) in tokens.iter().enumerate() {
                        let s = line_start + step * idx as f64;
                        let e = line_start + step * (idx + 1) as f64;
                        words.push(((*token).to_owned(), s, Some(e)));
                    }
                }
            }
            words.extend(stamps.iter().enumerate().map(|(i, (_, from, start))| {
                let next = stamps.get(i + 1);
                let piece = &body[*from..next.map_or(body.len(), |part| part.0)];
                label.push_str(piece);
                (
                    piece.to_owned(),
                    (*start + shift).max(0.0),
                    next.map(|part| (part.2 + shift).max(0.0)),
                )
            }));
            lines.push(finish(label.trim().to_owned(), words, None));
        }
    }
    let mut lyrics = Lyrics::new(lines);
    lyrics.cues = line_cues(raw, duration);
    lyrics
}

fn ttml_time(label: &str) -> Option<f64> {
    let label = label.trim();
    let seconds = if let Some(ms) = label.strip_suffix("ms") {
        ms.parse::<f64>().ok()? / 1000.0
    } else if let Some(seconds) = label.strip_suffix('s') {
        seconds.parse::<f64>().ok()?
    } else {
        let mut seconds = 0.0;
        for unit in label.split(':') {
            seconds = seconds * 60.0 + unit.parse::<f64>().ok()?;
        }
        seconds
    };
    (seconds.is_finite() && (0.0..86_400.0).contains(&seconds)).then_some(seconds)
}

pub fn ttml(raw: &str) -> Lyrics {
    let options = roxmltree::ParsingOptions {
        nodes_limit: 24_000,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(raw, options) else {
        return Lyrics::default();
    };
    let mut lines = Vec::new();
    let mut cues = Vec::new();
    for line in doc
        .descendants()
        .filter(|node| node.tag_name().name() == "p")
        .take(1600)
    {
        let mut sylls = Vec::new();
        for node in line
            .descendants()
            .filter(|node| node.tag_name().name() == "span")
            .take(300)
        {
            let Some(start) = node.attribute("begin").and_then(ttml_time) else {
                continue;
            };
            let stop = node.attribute("end").and_then(ttml_time).or_else(|| {
                node.attribute("dur")
                    .and_then(ttml_time)
                    .map(|duration| start + duration)
            });
            if node
                .descendants()
                .skip(1)
                .any(|child| child.attribute("begin").is_some())
                || node.ancestors().any(|parent| {
                    parent.attributes().any(|attr| {
                        attr.name() == "role"
                            && matches!(attr.value(), "x-bg" | "x-translation" | "x-roman")
                    })
                })
            {
                continue;
            }
            let mut text: String = node
                .descendants()
                .filter(|child| child.is_text())
                .filter_map(|child| child.text())
                .collect();
            if text.trim().is_empty() {
                continue;
            }
            if !text.ends_with(char::is_whitespace)
                && node.next_sibling().is_some_and(|sib| {
                    sib.is_text()
                        && sib.text().is_some_and(|t| {
                            !t.is_empty() && t.chars().all(char::is_whitespace)
                        })
                })
            {
                text.push(' ');
            }
            sylls.push((text, start, stop.unwrap_or(start)));
        }
        let words = group_syllables(sylls);
        let label = words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let start = line.attribute("begin").and_then(ttml_time);
        let end = line
            .attribute("end")
            .and_then(ttml_time)
            .or_else(|| Some(start? + line.attribute("dur").and_then(ttml_time)?));
        if let Some(start) = start {
            let cue = if words.is_empty() {
                line.descendants()
                    .filter(|node| node.is_text())
                    .filter_map(|node| node.text())
                    .collect::<String>()
            } else {
                String::new()
            };
            cues.push((start, end.unwrap_or(0.), cue.trim().to_owned()));
        }
        if !words.is_empty() {
            lines.push(Line { text: label, words });
        }
    }
    let mut lyrics = Lyrics::new(lines);
    lyrics.cues = finish_cues(cues, 0.);
    lyrics
}

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub seconds: f64,
    pub observed: Instant,
    pub playing: bool,
    pub rate: f64,
}

impl Default for Position {
    fn default() -> Self {
        Self {
            seconds: 0.0,
            observed: Instant::now(),
            playing: false,
            rate: 1.0,
        }
    }
}

impl Position {
    pub fn at(self, now: Instant) -> f64 {
        self.seconds
            + if self.playing {
                now.saturating_duration_since(self.observed).as_secs_f64() * self.rate
            } else {
                0.0
            }
    }
}

pub fn sample_lyrics() -> Lyrics {
    lrc("[00:00.00]<00:00.00>Follow <00:00.63>the <00:01.09>lights <00:01.94>across <00:02.53>the <00:02.89>water<00:03.90>\n\
         [00:04.00]<00:04.00>Still <00:04.82>currents <00:05.64>carry <00:06.42>us <00:07.05>home<00:07.96>\n\
         [00:08.00]<00:08.00>Every <00:08.71>shadow <00:09.49>keeps <00:10.14>its <00:10.65>shape<00:11.87>\n\
         [00:12.00]<00:12.00>When <00:12.65>the <00:13.00>morning <00:13.87>finds <00:14.59>the <00:15.05>shore<00:15.96>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn exact_words_timed_gaps_and_seek() {
        let words = lrc("[offset:+100]\n[00:00.00]<00:00.20>One <00:00.96>two<00:01.18>\n[00:04.20]Line-only.\n[00:05.20]<00:05.20>Again<00:05.55>");
        assert!(words.active(0.29).is_none());
        assert_eq!(words.active(0.31).unwrap().0.words[0].text, "One");
        assert_eq!(words.active(1.07).unwrap().1, 1);
        assert!(words.active(1.3).is_none());
        assert!(words.active(4.3).is_none());
        assert_eq!(words.active(5.45).unwrap().0.text, "Again");
        assert_eq!(words.active(0.31).unwrap().1, 0);
    }

    #[test]
    fn ordinary_and_enhanced_lrc_can_share_a_recording() {
        let lyrics = lrc_with_duration("[00:01.00]Opening line\n[00:02.00]\n[00:03.00]First <00:03.70>next<00:04.00>\n[00:05.00][00:07.00]Refrain", 8.0);
        assert!(lyrics.has_lines());
        assert_eq!(lyrics.line_at(1.5), Some("Opening line"));
        assert!(lyrics.active(1.5).is_none());
        assert!(lyrics.line_at(2.5).is_none());
        assert_eq!(lyrics.active(3.1).unwrap().0.words[0].text, "First");
        assert_eq!(lyrics.active(3.8).unwrap().1, 1);
        assert!(lyrics.line_at(3.8).is_none());
        assert_eq!(lyrics.line_at(5.0), Some("Refrain"));
        assert_eq!(lyrics.line_at(7.8), Some("Refrain"));
        assert!(lyrics.line_at(8.0).is_none());
        assert!(!lrc("[00:01.00]\n[00:02.00]").has_lines());
    }

    #[test]
    fn provider_short_word_end_and_resting_pose() {
        let lyrics = yaml("lines:\n- text: First next\n  words:\n  - {text: First, start_ms: 1000, end_ms: 1010}\n  - {text: next, start_ms: 1400, end_ms: 1750}");
        assert!(lyrics.active(1.009).is_some());
        assert!(lyrics.active(1.010).is_none());
        assert_eq!(lyrics.display(1.1).unwrap().2, 1.0);
        assert!(lyrics.display(1.35).is_none());
        assert_eq!(lyrics.display(1.4).unwrap().1, 1);
    }

    #[test]
    fn provider_word_ends_and_playback_clock() {
        let lyrics = yaml("lines:\n- text: First last\n  end_ms: 2200\n  words:\n  - {text: First, start_ms: 250, end_ms: 500}\n  - {text: last, start_ms: 1800}\n- {text: line only, start_ms: 3000}\n");
        assert_eq!(lyrics.active(0.25).unwrap().1, 0);
        assert!(lyrics.active(0.6).is_none());
        assert_eq!(lyrics.active(1.9).unwrap().1, 1);
        assert!(lyrics.active(3.1).is_none());
        let now = Instant::now();
        let frame = Position {
            seconds: 34.0,
            observed: now - Duration::from_millis(600),
            playing: true,
            rate: 1.25,
        };
        assert_eq!(frame.at(now), 34.75);
        assert_eq!(
            Position {
                playing: false,
                ..frame
            }
            .at(now),
            34.0
        );
    }

    #[test]
    fn estimates_even_word_intervals_and_keeps_provider_times() {
        let lyrics = lrc_with_duration(
            "[00:02.00]Wait  for us\n[00:08.00]<00:08.300>Exact <00:09.50>timing<00:10.00>\n[00:12.00]We know",
            16.0,
        );
        assert!(lyrics.estimated_at(1.9).is_none());
        let (line, word, phase) = lyrics.estimated_at(5.0).unwrap();
        assert_eq!((word, phase), (1, 0.5));
        assert_eq!(line.words[word].text, "for");
        assert_eq!(line.words[word].start, 4.0);
        assert_eq!(line.words[word].end, 6.0);
        assert!(lyrics.estimated_at(8.0).is_none());
        assert_eq!(lyrics.active(9.1).unwrap().1, 0);
        assert_eq!(lyrics.active(9.55).unwrap().1, 1);
        assert_eq!(lyrics.estimated_at(14.0).unwrap().1, 1);
        assert!(lyrics.estimated_at(16.0).is_none());
        assert_eq!(lyrics.estimated_at(2.1).unwrap().1, 0);
    }

    #[test]
    fn ttml_preserves_span_boundaries_and_skips_line_only_cues() {
        let data = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div>
        <p begin="00:02.000" end="00:04.900"><span begin="00:02.030" end="2.82s">First</span>
        <span begin="3.10s" dur="300ms">second</span></p><p begin="9s" end="16s">Only a line</p>
        </div></body></tt>"#;
        let lyrics = ttml(data);
        assert_eq!(lyrics.lines.len(), 1);
        assert_eq!(lyrics.active(2.05).unwrap().0.words[0].text, "First");
        assert!(lyrics.active(2.95).is_none());
        assert_eq!(lyrics.active(3.2).unwrap().1, 1);
        assert!(lyrics.active(3.41).is_none());
        assert_eq!(lyrics.estimated_at(11.5).unwrap().1, 1);
        assert!(lyrics.estimated_at(16.0).is_none());

        let grouped = ttml(
            r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div>
            <p begin="10.0s" end="12.5s"><span begin="10.0s" end="10.5s">Hel</span><span begin="10.5s" end="11.0s">lo</span> <span begin="11.0s" end="12.0s">world</span><span ttm:role="x-bg" begin="11.5s" end="12.4s"><span begin="11.5s" end="12.4s">(oh)</span></span></p>
            </div></body></tt>"#,
        );
        assert_eq!(grouped.lines[0].text, "Hello world");
        assert_eq!(grouped.lines[0].words.len(), 2);
        assert!((grouped.lines[0].words[0].end - 11.0).abs() < 0.001);
    }

    #[test]
    fn yaml_tolerates_float_timestamps_and_malformed_entries() {
        let raw = "version: '1.0'\nlines:\n- text: Hold on\n  start_ms: 1500.5\n  words:\n  - {text: 'Hold ', start_ms: 1500.5}\n  - {text: 'on', start_ms: 2100.25}\n- text: bad\n  words:\n  - {text: null, start_ms: nope}\n- text: Next\n  start_ms: 4200\n  words:\n  - {text: Next, start_ms: 4200, end_ms: 4800}\n";
        let lyrics = yaml_with_duration(raw, 10.0);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.active(1.6).unwrap().0.words[0].text, "Hold");
        // Without line end_ms, the final word of line 0 holds until next line start (4.2s).
        assert_eq!(lyrics.active(3.5).unwrap().1, 1);
        assert_eq!(lyrics.active(4.3).unwrap().0.text, "Next");
    }

    #[test]
    fn enhanced_lrc_supports_repeated_line_stamps_and_prefix() {
        let raw = "[00:01.00][00:11.00]Wait for <00:02.00>me<00:02.60>";
        let lyrics = lrc_with_duration(raw, 15.0);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.active(1.1).unwrap().0.words[0].text, "Wait");
        assert_eq!(lyrics.active(1.6).unwrap().1, 1);
        assert_eq!(lyrics.active(2.2).unwrap().1, 2);
        assert_eq!(lyrics.active(11.6).unwrap().1, 1);
        assert_eq!(lyrics.active(12.2).unwrap().1, 2);
    }

    #[test]
    fn timeline_merges_word_sync_and_cues_with_continuous_focus() {
        let raw = concat!(
            "[00:02.00]Opening <00:02.50>line\n",
            "[00:04.00]Next estimated line\n",
            "[00:08.00]",
        );
        let lyrics = lrc_with_duration(raw, 10.0);
        // Word-timed line active
        let a = lyrics.timeline_at(2.1).unwrap();
        assert_eq!(a.lines.len(), 2);
        assert_eq!(a.active_line, 0);
        assert_eq!(a.active_word, 0);
        assert!(!a.estimated);

        // Near cross-line transition, focus_line glides continuously without jump
        let before = lyrics.timeline_at(3.99).unwrap().focus_line;
        let after = lyrics.timeline_at(4.01).unwrap().focus_line;
        assert!((after - before).abs() < 0.12, "before={before} after={after}");

        // Second line comes from estimated LRCLIB cues and advances word-by-word
        let est = lyrics.timeline_at(5.5).unwrap();
        assert_eq!(est.active_line, 1);
        assert_eq!(est.active_word, 1);
        assert!(est.estimated);
    }

    #[test]
    fn timeline_handles_medium_and_long_gaps_without_jumping() {
        let lyrics = lrc_with_duration(
            concat!(
                "[00:05.00]<00:05.00>Gone <00:05.80>too <00:06.20>far<00:06.60>\n",
                "[00:09.80]<00:09.80>Stop <00:10.50>thinking<00:11.60>\n",
                "[00:22.00]<00:22.00>New <00:22.60>person<00:23.50>",
            ),
            26.0,
        );

        let mut prev_focus: Option<f32> = None;
        let mut prev_fade: f32 = 0.0;
        let mut prev_bridge_progress: Option<f32> = None;
        let mut saw_long_silence = false;
        for step in 0..=1250 {
            let t = step as f64 * 0.02;
            let state = lyrics.timeline_at(t);
            if t >= 6.2 && t <= 10.2 {
                let tl = state
                    .as_ref()
                    .expect("medium 3.2s gap must remain continuously visible");
                assert_eq!(tl.fade, 1.0, "medium gap must not fade out at t={t:.2}");
            }
            if t >= 6.2 && t < 9.8 {
                let tl = state.as_ref().unwrap();
                assert_eq!(tl.active_line, 0, "must stay on active line 0 across 3.2s gap at t={t:.2}");
                if let Some(pp) = prev_bridge_progress {
                    assert!(
                        tl.progress >= pp - 1e-4,
                        "bridge progress moved backwards at t={t:.2}: {pp} -> {}",
                        tl.progress
                    );
                }
                prev_bridge_progress = Some(tl.progress);
            }
            if t > 14.5 && t < 19.2 {
                let tl = state
                    .as_ref()
                    .expect("long instrumental gap keeps Timeline alive in wave mode");
                assert!(
                    tl.fade == 0.0 && tl.instrumental >= 0.99,
                    "long instrumental break should show full wave at t={t:.2} (fade={}, inst={})",
                    tl.fade,
                    tl.instrumental
                );
                saw_long_silence = true;
            }
            if let Some(tl) = &state {
                assert!((0.0..=1.0).contains(&tl.fade), "fade out of range at t={t:.2}");
                if let Some(pf) = prev_focus {
                    assert!(
                        tl.focus_line >= pf - 1e-4 && (tl.focus_line - pf).abs() < 0.12,
                        "focus_line jumped/reverted at t={t:.2}: {pf} -> {}",
                        tl.focus_line
                    );
                }
                assert!(
                    (tl.fade - prev_fade).abs() < 0.06,
                    "fade jumped abruptly at t={t:.2}: {prev_fade} -> {}",
                    tl.fade
                );
                prev_focus = Some(tl.focus_line);
                prev_fade = tl.fade;
            } else {
                assert!(
                    prev_fade < 0.06,
                    "timeline disappeared abruptly before fading to zero at t={t:.2} (prev_fade={prev_fade})"
                );
                prev_focus = None;
                prev_fade = 0.0;
            }
        }
        assert!(saw_long_silence);
    }

    #[test]
    fn record_slowly_fades_sentence_gaps_over_one_and_a_half_seconds() {
        let gap_words = lrc_with_duration(
            "[00:01.00]<00:01.00>First <00:01.50>line<00:02.00>\n[00:08.00]<00:08.00>Next<00:09.00>",
            10.0,
        );
        // Active & brief 0.32s resting pose hold full opacity.
        assert_eq!(gap_words.record_at(1.7).unwrap().fade, 1.0);
        assert_eq!(gap_words.record_at(2.2).unwrap().fade, 1.0);
        // Slowly fades across 1.5s from 2.32s to 3.82s instead of snapping off.
        let mid = gap_words.record_at(3.07).unwrap();
        assert!((mid.fade - 0.5).abs() < 0.02, "expected ~0.5 mid-fade, got {}", mid.fade);
        assert!(gap_words.record_at(3.75).unwrap().fade > 0.0);
        assert!(gap_words.record_at(3.85).is_none());
        // Next sentence returns at full opacity.
        let next = gap_words.record_at(8.2).unwrap();
        assert_eq!((next.fade, next.line.text.as_str()), (1.0, "Next"));

        // Estimated line-only cues fade out over 1.5s after cue end as well.
        let gap_cues = lrc_with_duration(
            "[00:01.00]Estimated line\n[00:03.00]\n[00:07.00]Later",
            10.0,
        );
        assert_eq!(gap_cues.record_at(2.5).unwrap().fade, 1.0);
        let cue_mid = gap_cues.record_at(3.75).unwrap();
        assert!(cue_mid.estimated && (cue_mid.fade - 0.5).abs() < 0.02);
        assert!(gap_cues.record_at(4.55).is_none());
    }
}
