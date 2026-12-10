//! Remove reasoning tags that a gateway leaves in the reply text.
//!
//! Some gateway models stream their reasoning as `<think>…</think>` inside the
//! text, and some leave only a stray closing tag such as `</think_24b82c79>`.
//! The bubble, speech and memory should see the answer alone, so
//! [`ReasoningText`] filters what `agent::chat_stream` emits and holds back a
//! tag that a chunk cut in half.

use std::mem;

/// Longest text that may still turn out to be a tag. A longer one is text.
const MAX_TAG_CHARS: usize = 64;

/// A streaming filter for reasoning tags.
#[derive(Debug, Default)]
pub struct ReasoningText {
    /// Text withheld because it may be the start of a tag, or reasoning that
    /// waits for its closing tag.
    held: String,
    /// An opening tag was seen and its closing tag has not arrived yet.
    in_block: bool,
}

impl ReasoningText {
    /// Feed one streamed chunk and return the part that is safe to show.
    pub fn push(&mut self, delta: &str) -> String {
        self.held.push_str(delta);
        let mut shown = String::new();
        loop {
            if self.in_block {
                // Reasoning stays withheld until its closing tag arrives.
                match self.held.find('<') {
                    Some(start) => match tag_at(&self.held[start..]) {
                        Tag::Complete { end, closes } => {
                            // Another opening tag inside the reasoning is not
                            // its end.
                            if closes {
                                self.in_block = false;
                            }
                            self.held.drain(..start + end);
                        }
                        Tag::Partial => break,
                        Tag::Text => {
                            self.held.drain(..start + 1);
                        }
                    },
                    None => break,
                }
                continue;
            }
            let Some(start) = self.held.find('<') else {
                shown.push_str(&mem::take(&mut self.held));
                break;
            };
            match tag_at(&self.held[start..]) {
                Tag::Complete { end, closes } => {
                    shown.push_str(&self.held[..start]);
                    self.held.drain(..start + end);
                    self.in_block = !closes;
                }
                Tag::Partial => {
                    shown.push_str(&self.held[..start]);
                    self.held.drain(..start);
                    break;
                }
                Tag::Text => {
                    shown.push_str(&self.held[..=start]);
                    self.held.drain(..start + 1);
                }
            }
        }
        shown
    }

    /// Return what was withheld once the reply is complete.
    ///
    /// A tag cut off at the end of the reply is dropped. Reasoning whose
    /// closing tag never came is returned: losing the whole reply would be
    /// worse than showing it.
    pub fn finish(&mut self) -> String {
        let held = mem::take(&mut self.held);
        if !self.in_block && matches!(tag_at(&held), Tag::Partial) {
            String::new()
        } else {
            self.in_block = false;
            held
        }
    }
}

/// What the text starting at `<` turned out to be.
enum Tag {
    /// The tag ends after `end` characters; `closes` tells an opening tag from
    /// a closing one.
    Complete { end: usize, closes: bool },
    /// The text is the beginning of a tag and may continue in the next chunk.
    Partial,
    /// The `<` is ordinary text.
    Text,
}

/// Classify the tag that starts at the first byte of `text`.
fn tag_at(text: &str) -> Tag {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'<') {
        return Tag::Text;
    }
    let mut index = 1;
    let closes = bytes.get(index) == Some(&b'/');
    if closes {
        index += 1;
    }
    let rest = &bytes[index.min(bytes.len())..];
    let name = &rest[..rest.len().min(5)];
    let opens_think = name.eq_ignore_ascii_case(&b"think"[..name.len()]);
    if !opens_think {
        return Tag::Text;
    }
    index += 5;
    loop {
        match bytes.get(index) {
            Some(b'>') => {
                return Tag::Complete {
                    end: index + 1,
                    closes,
                };
            }
            Some(b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-') => index += 1,
            Some(_) => return Tag::Text,
            None => return Tag::Partial,
        }
        if index > MAX_TAG_CHARS {
            return Tag::Text;
        }
    }
}

/// Filter a complete reply at once.
pub fn strip_reasoning_tags(text: &str) -> String {
    let mut filter = ReasoningText::default();
    let mut shown = filter.push(text);
    shown.push_str(&filter.finish());
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(chunks: &[&str]) -> String {
        let mut filter = ReasoningText::default();
        let mut shown = String::new();
        for chunk in chunks {
            shown.push_str(&filter.push(chunk));
        }
        shown.push_str(&filter.finish());
        shown
    }

    #[test]
    fn stray_closing_tags_are_removed_even_when_a_chunk_cuts_them() {
        // A reply from the fifth acceptance run of step-5.
        let whole = "要我帮你设个提醒吗？</think_24b82c79>\n if</think_24b82c79>明天早上 9 点";
        assert_eq!(
            strip_reasoning_tags(whole),
            "要我帮你设个提醒吗？\n if明天早上 9 点"
        );
        assert_eq!(
            stream(&["要我帮你设个提醒吗？</thi", "nk_24b82c79> 明天"]),
            "要我帮你设个提醒吗？ 明天"
        );
    }

    #[test]
    fn reasoning_blocks_stay_out_of_the_shown_text() {
        assert_eq!(
            stream(&["<think>先想一下", "再想想</think>", "答案"]),
            "答案"
        );
        assert_eq!(stream(&["<THINK>x</THINK>答案"]), "答案");
        assert_eq!(stream(&["前言<think_abc>推理</think_abc>结语"]), "前言结语");
        assert_eq!(stream(&["ab<thi", "nk>推理</think>ok"]), "abok");
        assert_eq!(strip_reasoning_tags("<think>x</think>你好"), "你好");
    }

    #[test]
    fn ordinary_text_is_shown_as_it_arrives() {
        let mut filter = ReasoningText::default();
        assert_eq!(filter.push("你好，"), "你好，");
        // A `<` at the end of a chunk waits for one more chunk at most.
        assert_eq!(filter.push("今天 a<"), "今天 a");
        assert_eq!(filter.push("b 且 c>d"), "<b 且 c>d");
        assert_eq!(filter.finish(), "");
    }

    #[test]
    fn other_angle_brackets_and_cut_off_tags_keep_the_text() {
        assert_eq!(stream(&["a < b <", " c"]), "a < b < c");
        assert_eq!(stream(&["<thinking about>"]), "<thinking about>");
        assert_eq!(stream(&["答案</thi"]), "答案");
        // Reasoning that never closes is still the reply the model produced.
        assert_eq!(stream(&["<think>只有推理"]), "只有推理");
    }
}
