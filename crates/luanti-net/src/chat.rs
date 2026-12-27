//! Port of `src/chat.{h,cpp}`, `src/chatmessage.h`, `src/chat_interface.h`,
//! plus the `util/enriched_string.{h,cpp}` slice and the `util/container.h`
//! `MutexedQueue` slice they need.
//!
//! Divergences (documented):
//! - `g_settings` does not exist here: weblink cache and the recent-buffer
//!   size are passed in explicitly instead of read from settings.
//! - `wstrgettext("Player names: ")` is the untranslated fallback string.
//! - `ChatPrompt::nickCompletion` takes the chat buffer as an explicit
//!   `Option<&mut ChatBuffer>` instead of holding a raw pointer.
//! - The wire codec always uses the surrogate-pair path
//!   (`NEED_SURROGATE_CODING == true`, as on Windows wchar_t builds); the
//!   Linux C++ build truncates code points above `0xFFFF` instead.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard};

use luanti_util::string::{
    my_tolower_wide, parse_color_string, split_wide, translate_string, utf8_to_wide,
    wide_to_utf8, WString,
};

use crate::serverpackets::{NetworkPacket, PacketError, PacketResult};

/// `video::SColor` (ARGB packed u32).
pub type SColor = u32;

/// `PLAYERNAME_ALLOWED_CHARS` (player.h).
pub const PLAYERNAME_ALLOWED_CHARS: &str =
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";

/// `WIDE_STRING_MAX_LEN` (serialize.h).
pub const WIDE_STRING_MAX_LEN: usize = 0xFFFF;

const WHITE: SColor = 0xFFFF_FFFF; // video::SColor(255,255,255,255)
const ESC: u32 = 0x1b;
const INT_MAX_COL: u32 = u32::MAX; // INT_MAX sentinel used for forced newlines

/// `iswspace()` for the ASCII locale the code is used under.
fn iswspace(c: u32) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0a | 0x0b | 0x0c | 0x0d)
}

// ---------------------------------------------------------------------------
// EnrichedString (util/enriched_string.{h,cpp})
// ---------------------------------------------------------------------------

/// Port of `EnrichedString`: a wide string with per-character colors.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnrichedString {
    string: WString,
    colors: Vec<SColor>,
    has_background: bool,
    default_color: SColor,
    background: SColor,
    default_length: usize,
}

impl EnrichedString {
    /// `EnrichedString()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `EnrichedString(std::wstring_view s, const video::SColor &color)`
    pub fn from_str(s: &WString, color: SColor) -> Self {
        let mut out = Self::default();
        out.add_at_end(&translate_string(s), color);
        out
    }

    /// `EnrichedString(std::wstring_view)` with the default (white) color.
    pub fn plain(s: &WString) -> Self {
        Self::from_str(s, WHITE)
    }

    fn new_raw(string: WString, colors: Vec<SColor>) -> Self {
        EnrichedString {
            string,
            colors,
            has_background: false,
            default_color: WHITE,
            background: 0,
            default_length: 0,
        }
    }

    /// `clear()`
    pub fn clear(&mut self) {
        self.string.clear();
        self.colors.clear();
        self.has_background = false;
        self.default_length = 0;
        self.default_color = WHITE;
        self.background = 0;
    }

    /// `addAtEnd(std::wstring_view s, SColor color)`
    pub fn add_at_end(&mut self, s: &WString, color: SColor) {
        let mut color = color;
        let mut use_default = self.default_length == self.string.len()
            && color == self.default_color;

        let mut i = 0;
        while i < s.len() {
            if s[i] != ESC {
                self.string.push(s[i]);
                self.colors.push(color);
                i += 1;
                continue;
            }
            i += 1;
            let mut start_index = i;
            let length;
            if i == s.len() {
                break;
            }
            if s[i] == b'(' as u32 {
                i += 1;
                start_index += 1;
                while i < s.len() && s[i] != b')' as u32 {
                    if s[i] == b'\\' as u32 {
                        i += 1;
                    }
                    i += 1;
                }
                length = i - start_index;
                i += 1;
            } else {
                i += 1;
                length = 1;
            }
            let escape_sequence = &s[start_index..start_index + length];
            let parts = split_wide(escape_sequence, '@' as u32, '\\' as u32);
            if parts.is_empty() {
                continue;
            }
            if parts[0] == wide_of("c") {
                if parts.len() < 2 {
                    continue;
                }
                if let Some(c) = parse_color_string(&wide_to_utf8(&parts[1]), 255) {
                    color = c;
                }

                // No longer use default color after first escape
                if use_default {
                    self.default_length = self.string.len();
                    use_default = false;
                }
            } else if parts[0] == wide_of("b") {
                if parts.len() < 2 {
                    continue;
                }
                if let Some(c) = parse_color_string(&wide_to_utf8(&parts[1]), 255) {
                    self.background = c;
                }
                self.has_background = true;
            }
        }

        // Update if no escape character was found
        if use_default {
            self.default_length = self.string.len();
        }
    }

    /// `operator+=(const EnrichedString &other)`
    pub fn append(&mut self, other: &EnrichedString) {
        let update_default_color = self.default_length == self.string.len();

        self.string.extend_from_slice(&other.string);
        self.colors.extend_from_slice(&other.colors);

        if update_default_color {
            self.default_length += other.default_length;
            self.update_default_color();
        }
    }

    /// `getNextLine(size_t *pos)`
    pub fn get_next_line(&self, pos: &mut usize) -> EnrichedString {
        let str_pos = *pos;
        let str_nl = self.string[str_pos.min(self.string.len())..]
            .iter()
            .position(|&c| c == b'\n' as u32)
            .map(|p| p + str_pos.min(self.string.len()))
            .unwrap_or(self.string.len());
        let line = self.substr(str_pos, str_nl - str_pos);
        *pos = str_pos + line.size() + 1;
        line
    }

    /// `substr(pos, len)`
    pub fn substr(&self, pos: usize, len: usize) -> EnrichedString {
        if pos >= self.string.len() {
            return EnrichedString::default();
        }
        let len = len.min(self.string.len() - pos);
        let mut out = EnrichedString::new_raw(
            self.string[pos..pos + len].to_vec(),
            self.colors[pos..pos + len].to_vec(),
        );
        out.has_background = self.has_background;
        out.background = self.background;
        if pos < self.default_length {
            out.default_length = (self.default_length - pos).min(out.size());
        }
        out.set_default_color(self.default_color);
        out
    }

    /// `setDefaultColor(color)`
    pub fn set_default_color(&mut self, color: SColor) {
        self.default_color = color;
        self.update_default_color();
    }

    /// `updateDefaultColor()`
    fn update_default_color(&mut self) {
        let n = self.default_length.min(self.colors.len());
        for c in self.colors[..n].iter_mut() {
            *c = self.default_color;
        }
    }

    pub fn get_string(&self) -> &WString {
        &self.string
    }

    pub fn get_colors(&self) -> &[SColor] {
        &self.colors
    }

    /// `getDefaultColor()`
    pub fn get_default_color(&self) -> SColor {
        self.default_color
    }

    pub fn is_empty(&self) -> bool {
        self.string.is_empty()
    }

    pub fn size(&self) -> usize {
        self.string.len()
    }
}

fn wide_of(s: &str) -> WString {
    utf8_to_wide(s)
}

// ---------------------------------------------------------------------------
// ChatBuffer (chat.{h,cpp})
// ---------------------------------------------------------------------------

/// `ChatLine`
#[derive(Debug, Clone, PartialEq)]
pub struct ChatLine {
    /// age in seconds
    pub age: f32,
    /// name of sending player, or empty if sent by server
    pub name: EnrichedString,
    /// message text
    pub text: EnrichedString,
}

impl ChatLine {
    pub fn new(name: EnrichedString, text: EnrichedString) -> Self {
        ChatLine { age: 0.0, name, text }
    }
}

/// `ChatFormattedFragment`
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatFormattedFragment {
    /// text string
    pub text: EnrichedString,
    /// starting column
    pub column: u32,
    /// web link is empty for most frags
    pub weblink: String,
}

/// `ChatFormattedLine`
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatFormattedLine {
    /// array of text fragments
    pub fragments: Vec<ChatFormattedFragment>,
    /// true if first line of one formatted ChatLine
    pub first: bool,
}

/// Cached weblink settings (upstream: `g_settings` keys
/// `clickable_chat_weblinks` / `chat_weblink_color`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeblinkSettings {
    pub color: SColor,
}

/// `ChatBuffer`
#[derive(Debug, Clone)]
pub struct ChatBuffer {
    scrollback: u32,
    unformatted: Vec<ChatLine>,

    cols: u32,
    rows: u32,
    scroll: i32,
    formatted: Vec<ChatFormattedLine>,
    empty_formatted_line: ChatFormattedLine,

    clickable_chat_weblinks: Option<WeblinkSettings>,
    lines_modified: bool,
}

impl ChatBuffer {
    /// `ChatBuffer(u32 scrollback)` (no settings: weblinks disabled).
    pub fn new(scrollback: u32) -> Self {
        Self::with_weblinks(scrollback, None)
    }

    pub fn with_weblinks(scrollback: u32, weblinks: Option<WeblinkSettings>) -> Self {
        let mut out = ChatBuffer {
            scrollback: scrollback.max(1),
            unformatted: Vec::new(),
            cols: 0,
            rows: 0,
            scroll: 0,
            formatted: Vec::new(),
            empty_formatted_line: ChatFormattedLine { fragments: Vec::new(), first: true },
            clickable_chat_weblinks: weblinks,
            lines_modified: true,
        };
        if let Some(w) = weblinks {
            // upstream: parseColorString(...) then setAlpha(255)
            out.clickable_chat_weblinks = Some(WeblinkSettings {
                color: (255 << 24) | (w.color & 0x00FF_FFFF),
            });
        }
        out
    }

    /// `addLine(name, text)`: appends, keeps formatted valid, ages scrollback.
    pub fn add_line(&mut self, name: EnrichedString, text: EnrichedString) {
        self.lines_modified = true;

        let line = ChatLine::new(name, text);
        self.unformatted.push(line.clone());

        if self.rows > 0 {
            // m_formatted is valid and must be kept valid
            let scrolled_at_bottom = self.scroll == self.get_bottom_scroll_pos();
            let cols = self.cols;
            let num_added =
                format_chat_line_impl(&line, cols, self.clickable_chat_weblinks, &mut self.formatted);
            if scrolled_at_bottom {
                self.scroll += num_added as i32;
            }
        }

        // Limit number of lines by m_scrollback
        if self.unformatted.len() as u32 > self.scrollback {
            let del = self.unformatted.len() as u32 - self.scrollback;
            self.delete_oldest(del);
        }
    }

    /// `clear()`
    pub fn clear(&mut self) {
        self.unformatted.clear();
        self.formatted.clear();
        self.scroll = 0;
        self.lines_modified = true;
    }

    /// `getLineCount()`
    pub fn get_line_count(&self) -> u32 {
        self.unformatted.len() as u32
    }

    /// `getLine(index)`
    pub fn get_line(&self, index: u32) -> &ChatLine {
        &self.unformatted[index as usize]
    }

    /// `step(dtime)`: increase each chat line's age by dtime.
    pub fn step(&mut self, dtime: f32) {
        for line in &mut self.unformatted {
            line.age += dtime;
        }
    }

    /// `deleteOldest(count)`
    pub fn delete_oldest(&mut self, count: u32) {
        let at_bottom = self.scroll == self.get_bottom_scroll_pos();

        let mut del_unformatted: usize = 0;
        let mut del_formatted: usize = 0;

        let mut count = count;
        while count > 0 && del_unformatted < self.unformatted.len() {
            del_unformatted += 1;

            // keep m_formatted in sync
            if del_formatted < self.formatted.len() {
                debug_assert!(self.formatted[del_formatted].first);
                del_formatted += 1;
                while del_formatted < self.formatted.len() && !self.formatted[del_formatted].first {
                    del_formatted += 1;
                }
            }

            count -= 1;
        }

        self.unformatted.drain(..del_unformatted);
        self.formatted.drain(..del_formatted);

        if del_unformatted > 0 {
            self.lines_modified = true;
        }

        if at_bottom {
            self.scroll = self.get_bottom_scroll_pos();
        } else {
            let scroll = self.scroll - del_formatted as i32;
            self.scroll_absolute(scroll);
        }
    }

    /// `deleteByAge(maxAge)`
    pub fn delete_by_age(&mut self, max_age: f32) {
        let mut count = 0;
        while (count as usize) < self.unformatted.len()
            && self.unformatted[count as usize].age > max_age
        {
            count += 1;
        }
        self.delete_oldest(count);
    }

    /// `getRows()`
    pub fn get_rows(&self) -> u32 {
        self.rows
    }

    /// `reformat(cols, rows)`: update console size and reformat all lines,
    /// restoring the scroll position in *unformatted* line terms.
    pub fn reformat(&mut self, cols: u32, rows: u32) {
        if cols == 0 || rows == 0 {
            self.cols = 0;
            self.rows = 0;
            self.scroll = 0;
            self.formatted.clear();
        } else if cols != self.cols || rows != self.rows {
            // Find out the scroll position in *unformatted* lines
            let mut restore_scroll_unformatted: usize = 0;
            let mut restore_scroll_formatted: usize = 0;
            let at_bottom = self.scroll == self.get_bottom_scroll_pos();
            if !at_bottom {
                for i in 0..self.scroll as usize {
                    if self.formatted[i].first {
                        restore_scroll_unformatted += 1;
                    }
                }
            }

            // If number of columns change, reformat everything
            if cols != self.cols {
                self.formatted.clear();
                let lines = self.unformatted.clone();
                let weblinks = self.clickable_chat_weblinks;
                for (i, line) in lines.iter().enumerate() {
                    if i == restore_scroll_unformatted {
                        restore_scroll_formatted = self.formatted.len();
                    }
                    format_chat_line_impl(line, cols, weblinks, &mut self.formatted);
                }
            }

            self.cols = cols;
            self.rows = rows;

            // Restore the scroll position
            if at_bottom {
                self.scroll_bottom();
            } else {
                self.scroll_absolute(restore_scroll_formatted as i32);
            }
        }
    }

    /// `getFormattedLine(row)`
    pub fn get_formatted_line(&self, row: u32) -> &ChatFormattedLine {
        let index = self.scroll + row as i32;
        if index >= 0 && index < self.formatted.len() as i32 {
            return &self.formatted[index as usize];
        }
        &self.empty_formatted_line
    }

    /// `scroll(rows)` (relative; positive = up)
    pub fn scroll(&mut self, rows: i32) {
        self.scroll_absolute(self.scroll + rows);
    }

    /// `scrollAbsolute(scroll)`
    pub fn scroll_absolute(&mut self, scroll: i32) {
        let top = self.get_top_scroll_pos();
        let bottom = self.get_bottom_scroll_pos();
        self.scroll = scroll.clamp(top, bottom);
    }

    /// `scrollBottom()`
    pub fn scroll_bottom(&mut self) {
        self.scroll = self.get_bottom_scroll_pos();
    }

    /// `getScrollPosition()`
    pub fn get_scroll_position(&self) -> i32 {
        self.scroll
    }

    /// `getLinesModified()` / `resetLinesModified()`
    pub fn get_lines_modified(&self) -> bool {
        self.lines_modified
    }

    pub fn reset_lines_modified(&mut self) {
        self.lines_modified = false;
    }

    /// `resize(scrollback)`
    pub fn resize(&mut self, scrollback: u32) {
        self.scrollback = scrollback;
        if self.unformatted.len() as u32 > self.scrollback {
            let del = self.unformatted.len() as u32 - self.scrollback;
            self.delete_oldest(del);
        }
    }

    /// `getTopScrollPos()`
    pub fn get_top_scroll_pos(&self) -> i32 {
        let formatted_count = self.formatted.len() as i32;
        let rows = self.rows as i32;
        if rows == 0 {
            return 0;
        }
        if formatted_count <= rows {
            return formatted_count - rows;
        }
        0
    }

    /// `getBottomScrollPos()`
    pub fn get_bottom_scroll_pos(&self) -> i32 {
        let formatted_count = self.formatted.len() as i32;
        let rows = self.rows as i32;
        if rows == 0 {
            return 0;
        }
        formatted_count - rows
    }

    /// `formatChatLine(line, cols, destination)`: word-wrap with hanging
    /// indent and force-split; weblink fragments when enabled.
    pub fn format_chat_line(
        &self,
        line: &ChatLine,
        cols: u32,
        destination: &mut Vec<ChatFormattedLine>,
    ) -> u32 {
        format_chat_line_impl(line, cols, self.clickable_chat_weblinks, destination)
    }
}

/// Free-standing body of `ChatBuffer::formatChatLine` (takes the weblink
/// cache explicitly to avoid borrow conflicts at call sites).
fn format_chat_line_impl(
    line: &ChatLine,
    cols: u32,
    clickable_chat_weblinks: Option<WeblinkSettings>,
    destination: &mut Vec<ChatFormattedLine>,
) -> u32 {
        let mut num_added: u32 = 0;
        let mut next_frags: Vec<ChatFormattedFragment> = Vec::new();
        let mut next_line = ChatFormattedLine::default();
        let mut out_column: u32 = 0;
        let mut in_pos: usize = 0;
        let hanging_indentation: u32;

        // Format the sender name and produce fragments
        if !line.name.is_empty() {
            next_frags.push(ChatFormattedFragment {
                text: EnrichedString::plain(&wide_of("<")),
                column: 0,
                weblink: String::new(),
            });
            next_frags.push(ChatFormattedFragment {
                text: line.name.clone(),
                column: 0,
                weblink: String::new(),
            });
            next_frags.push(ChatFormattedFragment {
                text: EnrichedString::plain(&wide_of("> ")),
                column: 0,
                weblink: String::new(),
            });
        }

        // Choose an indentation level
        if line.name.is_empty() {
            // Server messages
            hanging_indentation = 0;
        } else if line.name.size() as u32 + 3 <= cols / 2 {
            // Names shorter than about half the console width
            hanging_indentation = line.name.size() as u32 + 3;
        } else {
            // Very long names
            hanging_indentation = 2;
        }
        // If there are no columns remaining after the indentation (window is
        // very narrow), we can't write anything
        if hanging_indentation >= cols {
            return 0;
        }

        next_line.first = true;
        // Set/use forced newline after the last frag in each line
        let mut mark_newline;

        // Produce fragments and layout them into lines
        while !next_frags.is_empty() || in_pos < line.text.size() {
            mark_newline = false; // now using this to USE line-end frag

            // Layout fragments into lines
            while !next_frags.is_empty() {
                let frag_is_newline = next_frags[0].column == INT_MAX_COL;
                let mut frag = next_frags.remove(0);

                if frag_is_newline {
                    mark_newline = true;
                }

                if frag.text.size() as u32 <= cols - out_column {
                    // Fragment fits into current line
                    frag.column = out_column;
                    out_column += frag.text.size() as u32;
                    next_line.fragments.push(frag);
                } else {
                    // Fragment does not fit into current line, so split it up
                    let take = (cols - out_column) as usize;
                    let mut temp = ChatFormattedFragment {
                        text: frag.text.substr(0, take),
                        column: out_column,
                        weblink: frag.weblink.clone(),
                    };
                    let _ = &mut temp;
                    next_line.fragments.push(temp);
                    frag.text = frag.text.substr(take, usize::MAX);
                    frag.column = 0;
                    out_column = cols;
                }

                if out_column == cols || mark_newline {
                    // End the current line
                    destination.push(std::mem::take(&mut next_line));
                    num_added += 1;
                    next_line.first = false;

                    out_column = hanging_indentation;
                    mark_newline = false;
                }
            }

            // Produce fragment(s) for next formatted line
            if in_pos >= line.text.size() {
                continue;
            }

            let linestring = line.text.get_string().clone();
            let mut remaining_in_output = cols - out_column;
            let mut var_http_pos: usize;
            mark_newline = false; // now using this to SET line-end frag

            // Construct all frags for next output line
            while !mark_newline {
                // Determine a fragment length <= the minimum of
                // remaining_in_{in,out}put. Try to end the fragment on a
                // word boundary.
                let mut frag_length: u32 = 0;
                let mut space_pos: u32 = 0;
                let remaining_in_input = (line.text.size() - in_pos) as u32;

                let weblinks_enabled = clickable_chat_weblinks.is_some();
                if weblinks_enabled {
                    // Note: usize::MAX on fail (mirrors npos arithmetic);
                    // offsets are relative to in_pos (upstream http_pos -= in_pos)
                    var_http_pos = linestring[in_pos..]
                        .windows(8)
                        .position(|w| w == wide_of("https://"))
                        .or_else(|| {
                            linestring[in_pos..]
                                .windows(7)
                                .position(|w| w == wide_of("http://"))
                        })
                        .unwrap_or(usize::MAX);
                } else {
                    var_http_pos = usize::MAX;
                }

                while frag_length < remaining_in_input && frag_length < remaining_in_output {
                    if iswspace(linestring[in_pos + frag_length as usize]) {
                        space_pos = frag_length;
                    }
                    frag_length += 1;
                }

                if var_http_pos >= remaining_in_output as usize {
                    // Http not in range, grab until space or EOL, halt as
                    // normal. (http_pos = npos is unsigned max)
                    mark_newline = true;
                } else if var_http_pos == 0 {
                    // At http, grab ALL until FIRST whitespace or end marker.
                    let mut frag_len: u32 = 6; // Frag is at least "http://"

                    // Chars to mark end of weblink
                    const DELIM_CHARS: &str = "';\"";
                    const TAILING_CHARS: &str = ",.";
                    let mut tempchar = linestring[in_pos + frag_len as usize];
                    while frag_len < remaining_in_input
                        && !iswspace(tempchar)
                        && !DELIM_CHARS.contains(char::from_u32(tempchar).unwrap_or('\0'))
                    {
                        frag_len += 1;
                        tempchar = linestring[in_pos + frag_len as usize];
                    }

                    // Remove trailing punctuation characters
                    let last = linestring[in_pos + frag_len as usize - 1];
                    if TAILING_CHARS.contains(char::from_u32(last).unwrap_or('\0')) {
                        frag_len -= 1;
                    }

                    space_pos = frag_len - 1;
                    frag_length = frag_len;
                    // This frag may need to be force-split.
                    if frag_length >= remaining_in_output {
                        mark_newline = true;
                    }
                } else {
                    // Http in range, grab until http, loop
                    space_pos = var_http_pos as u32 - 1;
                    frag_length = var_http_pos as u32;
                }

                // Include trailing space in current frag
                if space_pos != 0 && frag_length < remaining_in_input {
                    frag_length = space_pos + 1;
                }

                let mut temp = ChatFormattedFragment {
                    text: line.text.substr(in_pos, frag_length as usize),
                    // A hack so this frag remembers mark_newline for the
                    // layout phase
                    column: if mark_newline { INT_MAX_COL } else { 0 },
                    weblink: String::new(),
                };

                if var_http_pos == 0 {
                    // Discard color stuff from the source frag
                    let mut colored = EnrichedString::new_raw(
                        temp.text.get_string().clone(),
                        Vec::new(),
                    );
                    let weblink_color =
                        clickable_chat_weblinks.map(|w| w.color).unwrap_or(WHITE);
                    colored.set_default_color(weblink_color);
                    temp.text = colored;
                    temp.weblink = wide_to_utf8(temp.text.get_string());
                } else {
                    temp.weblink.clear();
                }
                next_frags.push(temp);
                in_pos += frag_length as usize;
                remaining_in_output -= frag_length.min(remaining_in_output);
            }
        }

        // End the last line
        if num_added == 0 || !next_line.fragments.is_empty() {
            destination.push(next_line);
            num_added += 1;
        }

        num_added
}

// ---------------------------------------------------------------------------
// ChatPrompt (chat.{h,cpp})
// ---------------------------------------------------------------------------

/// `ChatPrompt::CursorOp`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorOp {
    Move,
    Select,
    Delete,
}

/// `ChatPrompt::CursorOpDir`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorOpDir {
    Left,
    Right,
}

/// `ChatPrompt::CursorOpScope`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorOpScope {
    Character,
    Word,
    Line,
    Selection,
}

/// `ChatPrompt::HistoryEntry`
#[derive(Debug, Clone, PartialEq)]
struct HistoryEntry {
    line: WString,
    /// If line is edited, saved holds the unedited version.
    saved: Option<WString>,
}

impl HistoryEntry {
    fn new(line: WString) -> Self {
        HistoryEntry { line, saved: None }
    }

    /// `HistoryEntry::operator==` (bit-exact port of the quirky logic).
    fn eq_upstream(&self, other: &HistoryEntry) -> bool {
        if self.line != other.line {
            return false;
        }
        if self.saved == other.saved {
            return true;
        }
        if (self.saved.is_none() || self.saved == Some(self.line.clone()))
            && (other.saved.is_none() || other.saved == Some(other.line.clone()))
        {
            return true;
        }
        false
    }
}

/// `ChatPrompt`
#[derive(Debug, Clone)]
pub struct ChatPrompt {
    /// prompt prefix
    prompt: WString,
    /// non-historical edited line
    line: WString,
    /// history buffer
    history: Vec<HistoryEntry>,
    /// history index (0 <= history_index <= history.len())
    history_index: usize,
    /// maximum number of history entries
    history_limit: u32,

    /// number of columns excluding columns reserved for the prompt
    cols: i32,
    /// start of visible portion (index into line)
    view: i32,
    /// cursor (index into line)
    cursor: i32,
    /// cursor length (length of selected portion of line)
    cursor_len: i32,
}

impl ChatPrompt {
    /// `ChatPrompt(prompt, history_limit)`
    pub fn new(prompt: &WString, history_limit: u32) -> Self {
        ChatPrompt {
            prompt: prompt.clone(),
            line: WString::new(),
            history: Vec::new(),
            history_index: 0,
            history_limit,
            cols: 0,
            view: 0,
            cursor: 0,
            cursor_len: 0,
        }
    }

    /// `getLineRef()`
    fn get_line_ref(&self) -> &WString {
        if self.history_index >= self.history.len() {
            &self.line
        } else {
            &self.history[self.history_index].line
        }
    }

    /// `makeLineRef()`
    fn make_line_ref(&mut self) -> &mut WString {
        if self.history_index >= self.history.len() {
            &mut self.line
        } else {
            let entry = &mut self.history[self.history_index];
            if entry.saved.is_none() {
                entry.saved = Some(entry.line.clone());
            }
            &mut entry.line
        }
    }

    /// `input(ch)`
    pub fn input_char(&mut self, ch: u32) {
        let cursor = self.cursor as usize;
        self.make_line_ref().insert(cursor, ch);
        self.cursor += 1;
        self.clamp_view();
    }

    /// `input(str)`
    pub fn input(&mut self, s: &WString) {
        let cursor = self.cursor as usize;
        self.make_line_ref().splice(cursor..cursor, s.clone());
        self.cursor += s.len() as i32;
        self.clamp_view();
    }

    /// `addToHistory(line)`
    pub fn add_to_history(&mut self, line: &WString) {
        let old_line = self.get_line_ref().clone();
        if self.history_index < self.history.len() {
            let index = self.history_index;
            let entry = &mut self.history[index];
            if entry.saved.is_some() && entry.line == *line {
                if let Some(saved) = entry.saved.take() {
                    entry.line = saved;
                }
                // Remove potential duplicates
                let target = HistoryEntry { line: entry.line.clone(), saved: None };
                let dup_before = self.history[..index].iter().position(|e| e.eq_upstream(&target));
                if let Some(dup) = dup_before {
                    self.history.remove(dup);
                } else if self.history[index + 1..].iter().any(|e| e.eq_upstream(&target)) {
                    self.history.remove(index);
                }
            }
        }
        let is_new_last = self
            .history
            .last()
            .is_none_or(|last| last.line != *line);
        if !line.is_empty() && is_new_last {
            let entry = HistoryEntry::new(line.clone());
            // Remove all duplicates
            self.history.retain(|e| !e.eq_upstream(&entry));
            // Push unique line
            self.history.push(entry);
        }
        if self.history.len() as u32 > self.history_limit {
            self.history.remove(0);
        }
        self.history_index = self.history.len();
        self.line = old_line;
    }

    /// `getLine()`
    pub fn get_line(&self) -> WString {
        self.get_line_ref().clone()
    }

    /// `getSelection()`
    pub fn get_selection(&self) -> WString {
        let line = self.get_line_ref();
        let start = self.cursor as usize;
        let len = self.cursor_len as usize;
        line[start.min(line.len())..(start + len).min(line.len())].to_vec()
    }

    /// `getCursorLength()`
    pub fn get_cursor_length(&self) -> i32 {
        self.cursor_len
    }

    /// `clear()`
    pub fn clear(&mut self) {
        self.make_line_ref().clear();
        self.view = 0;
        self.cursor = 0;
    }

    /// `replace(line)`: returns the previous line.
    pub fn replace(&mut self, line: &WString) -> WString {
        let old_line = self.get_line_ref().clone();
        *self.make_line_ref() = line.clone();
        self.view = line.len() as i32;
        self.cursor = line.len() as i32;
        self.clamp_view();
        old_line
    }

    /// `historyPrev()`
    pub fn history_prev(&mut self) {
        if self.history_index != 0 {
            self.history_index -= 1;
            let len = self.get_line_ref().len() as i32;
            self.view = len;
            self.cursor = len;
            self.clamp_view();
        }
    }

    /// `historyNext()`
    pub fn history_next(&mut self) {
        if self.history_index < self.history.len() {
            self.history_index += 1;
            let len = self.get_line_ref().len() as i32;
            self.view = len;
            self.cursor = len;
            self.clamp_view();
        }
    }

    /// `nickCompletion(names)` with the chat buffer passed explicitly.
    /// Multiple ambiguous completions are printed into the buffer (or to
    /// stderr when no buffer is given).
    pub fn nick_completion(
        &mut self,
        names: &BTreeSet<String>,
        mut chat_buffer: Option<&mut ChatBuffer>,
    ) {
        let line = self.get_line_ref().clone();

        // Search for the nickname around the cursor
        let mut prefix_start = self.cursor as usize;
        let mut prefix_end = self.cursor as usize;

        let is_playername_char = |c: u32| -> bool {
            if c > 0x7F {
                return false;
            }
            let c = c as u8 as char;
            PLAYERNAME_ALLOWED_CHARS.contains(c)
        };

        let at = |s: &WString, i: usize| -> u32 { if i < s.len() { s[i] } else { 0 } };

        while prefix_start > 0 && is_playername_char(at(&line, prefix_start - 1)) {
            prefix_start -= 1;
        }
        while prefix_end < line.len() && is_playername_char(at(&line, prefix_end)) {
            prefix_end += 1;
        }
        if prefix_start == prefix_end {
            return;
        }
        let prefix = line[prefix_start..prefix_end].to_vec();

        let mut completions: Vec<WString> = Vec::new(); // case-insensitive matches
        let mut shortest: WString = Vec::new(); // shortest common nickname prefix
        for name in names {
            let completion = utf8_to_wide(name);
            if !str_starts_with_wide(&completion, &prefix, true) {
                continue;
            }

            completions.push(completion.clone());

            if shortest.is_empty() {
                shortest = completion;
            } else {
                // >1 completion: trim to common characters
                let mut did_cut = false;
                let limit = shortest.len().min(completion.len());
                for i in prefix.len()..limit {
                    if my_tolower_wide(shortest[i]) != my_tolower_wide(completion[i]) {
                        shortest.truncate(i);
                        did_cut = true;
                        break;
                    }
                }
                // Same prefix but difference in length --> pick shorter name.
                if !did_cut && completion.len() < shortest.len() {
                    shortest = completion;
                }
            }
        }

        if completions.is_empty() {
            return;
        }

        if completions.len() > 1 && prefix.len() == shortest.len() {
            let mut options = wide_of("Player names: ");
            for v in &completions {
                options.extend_from_slice(v);
                options.extend_from_slice(&wide_of(", "));
            }
            options.truncate(options.len() - 2); // ", "

            if let Some(buf) = chat_buffer.as_deref_mut() {
                buf.add_line(
                    EnrichedString::default(),
                    EnrichedString::from_str(&options, (255 << 24) | (200 << 16) | (200 << 8) | 200),
                );
            } else {
                eprintln!("{}", wide_to_utf8(&options));
            }
            return;
        }

        if completions.len() == 1 {
            if prefix.len() == line.len() {
                shortest.extend_from_slice(&wide_of(": "));
            } else if prefix_end == line.len() {
                shortest.extend_from_slice(&wide_of(" "));
            }
        }

        let target = self.make_line_ref();
        target.splice(
            prefix_start..prefix_end.min(target.len()),
            shortest.clone(),
        );
        self.cursor = (prefix_start + shortest.len()) as i32;
        self.cursor_len = 0;
        self.clamp_view();
    }

    /// `reformat(cols)`
    pub fn reformat(&mut self, cols: u32) {
        if (cols as i32) <= self.prompt.len() as i32 {
            self.cols = 0;
            self.view = self.cursor;
        } else {
            let length = self.get_line_ref().len() as i32;
            let was_at_end = self.view + self.cols >= length + 1;
            self.cols = cols as i32 - self.prompt.len() as i32;
            if was_at_end {
                self.view = length;
            }
            self.clamp_view();
        }
    }

    /// `getVisiblePortion()`
    pub fn get_visible_portion(&self) -> WString {
        let line_ref = self.get_line_ref();
        if self.view as usize >= line_ref.len() {
            return self.prompt.clone();
        }
        let start = self.view as usize;
        let end = (start + self.cols.max(0) as usize).min(line_ref.len());
        let mut out = self.prompt.clone();
        out.extend_from_slice(&line_ref[start..end]);
        out
    }

    /// `getVisibleCursorPosition()` (-1 if invalid)
    pub fn get_visible_cursor_position(&self) -> i32 {
        self.cursor - self.view + self.prompt.len() as i32
    }

    /// `cursorOperation(op, dir, scope)`
    pub fn cursor_operation(&mut self, op: CursorOp, dir: CursorOpDir, scope: CursorOpScope) {
        let old_cursor = self.cursor;
        let mut new_cursor = self.cursor;

        let line = self.get_line_ref().clone();
        let length = line.len() as i32;
        let increment = if dir == CursorOpDir::Right { 1 } else { -1 };

        match scope {
            CursorOpScope::Character => new_cursor += increment,
            CursorOpScope::Word => {
                let at = |i: i32| -> u32 { line[i as usize] };
                if dir == CursorOpDir::Right {
                    // skip one word to the right
                    while new_cursor < length && iswspace(at(new_cursor)) {
                        new_cursor += 1;
                    }
                    while new_cursor < length && !iswspace(at(new_cursor)) {
                        new_cursor += 1;
                    }
                    while new_cursor < length && iswspace(at(new_cursor)) {
                        new_cursor += 1;
                    }
                } else {
                    // skip one word to the left
                    while new_cursor >= 1 && iswspace(at(new_cursor - 1)) {
                        new_cursor -= 1;
                    }
                    while new_cursor >= 1 && !iswspace(at(new_cursor - 1)) {
                        new_cursor -= 1;
                    }
                }
            }
            CursorOpScope::Line => new_cursor += increment * length,
            CursorOpScope::Selection => {}
        }

        new_cursor = new_cursor.clamp(0, length);

        match op {
            CursorOp::Move => {
                self.cursor = new_cursor;
                self.cursor_len = 0;
            }
            CursorOp::Delete => {
                if self.cursor_len > 0 {
                    // Delete selected text first
                    let start = self.cursor as usize;
                    let end = start + self.cursor_len as usize;
                    self.make_line_ref().drain(start..end);
                } else {
                    self.cursor = new_cursor.min(old_cursor);
                    let start = self.cursor as usize;
                    let end = start + (new_cursor - old_cursor).abs() as usize;
                    self.make_line_ref().drain(start..end);
                }
                self.cursor_len = 0;
            }
            CursorOp::Select => {
                if scope == CursorOpScope::Line {
                    self.cursor = 0;
                    self.cursor_len = length;
                } else {
                    self.cursor = new_cursor.min(old_cursor);
                    self.cursor_len += (new_cursor - old_cursor).abs();
                    self.cursor_len = self.cursor_len.min(length - self.cursor);
                }
            }
        }

        self.clamp_view();
    }

    /// `clampView()`: ensure 0 <= view <= cursor < view + cols; if the line
    /// can be fully shown set view to zero, else view <= line.len()+1-cols.
    fn clamp_view(&mut self) {
        let length = self.get_line_ref().len() as i32;
        if length + 1 <= self.cols {
            self.view = 0;
        } else {
            self.view = self.view.min(length + 1 - self.cols);
            self.view = self.view.min(self.cursor);
            self.view = self.view.max(self.cursor - self.cols + 1);
            self.view = self.view.max(0);
        }
    }
}

/// `str_starts_with` over wide strings with case insensitivity.
fn str_starts_with_wide(s: &[u32], prefix: &[u32], case_insensitive: bool) -> bool {
    if prefix.len() > s.len() {
        return false;
    }
    for i in 0..prefix.len() {
        let cmp = if case_insensitive {
            my_tolower_wide(s[i]) == my_tolower_wide(prefix[i])
        } else {
            s[i] == prefix[i]
        };
        if !cmp {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// ChatBackend (chat.{h,cpp})
// ---------------------------------------------------------------------------

/// `ChatBackend`
#[derive(Debug, Clone)]
pub struct ChatBackend {
    console_buffer: ChatBuffer,
    recent_buffer: ChatBuffer,
    prompt: ChatPrompt,
}

impl ChatBackend {
    /// `ChatBackend()`: console buffer 1500, recent buffer 6, prompt "]".
    pub fn new() -> Self {
        // Buffer wiring is now explicit per-call (see nick_completion).
        ChatBackend {
            console_buffer: ChatBuffer::new(1500),
            recent_buffer: ChatBuffer::new(6),
            prompt: ChatPrompt::new(&wide_of("]"), 1500),
        }
    }

    /// `addMessage(name, text)`: a message may span multiple lines.
    pub fn add_message(&mut self, name: &WString, text: WString) {
        let ename = EnrichedString::plain(name);
        let etext = EnrichedString::plain(&text);

        let mut str_pos = 0;
        while str_pos < etext.size() {
            let line = etext.get_next_line(&mut str_pos);

            self.console_buffer.add_line(ename.clone(), line.clone());
            self.recent_buffer.add_line(ename.clone(), line);
        }
    }

    /// `addUnparsedMessage(line)`
    pub fn add_unparsed_message(&mut self, message: &WString) {
        if message.len() >= 2 && message[0] == b'<' as u32 {
            let closing = message[1..]
                .iter()
                .position(|&c| c == b'>' as u32)
                .map(|p| p + 1);
            if let Some(closing) = closing {
                if closing + 2 <= message.len() && message[closing + 1] == b' ' as u32 {
                    let name = message[1..closing].to_vec();
                    let text = message[closing + 2..].to_vec();
                    self.add_message(&name, text);
                    return;
                }
            }
        }

        // Unable to parse, probably a server message.
        self.add_message(&WString::new(), message.clone());
    }

    pub fn get_console_buffer(&mut self) -> &mut ChatBuffer {
        &mut self.console_buffer
    }

    pub fn get_recent_buffer(&mut self) -> &mut ChatBuffer {
        &mut self.recent_buffer
    }

    /// `getRecentChat()`: concatenate all recent messages.
    pub fn get_recent_chat(&self) -> EnrichedString {
        let mut result = EnrichedString::default();
        for i in 0..self.recent_buffer.get_line_count() {
            let line = self.recent_buffer.get_line(i);
            if i != 0 {
                result.append(&EnrichedString::plain(&wide_of("\n")));
            }
            if !line.name.is_empty() {
                result.append(&EnrichedString::plain(&wide_of("<")));
                result.append(&line.name);
                result.append(&EnrichedString::plain(&wide_of("> ")));
            }
            result.append(&line.text);
        }
        result
    }

    pub fn get_prompt(&mut self) -> &mut ChatPrompt {
        &mut self.prompt
    }

    /// `reformat(cols, rows)`
    pub fn reformat(&mut self, cols: u32, rows: u32) {
        self.console_buffer.reformat(cols, rows);
        // no need to reformat m_recent_buffer, its formatted lines are unused
        self.prompt.reformat(cols);
    }

    /// `clearRecentChat()`
    pub fn clear_recent_chat(&mut self) {
        self.recent_buffer.clear();
    }

    /// `applySettings()`: upstream reads `recent_chat_messages` from
    /// settings and clamps to [2, 20]; the value is passed in here.
    pub fn apply_settings(&mut self, recent_lines: u32) {
        let recent_lines = recent_lines.clamp(2, 20);
        self.recent_buffer.resize(recent_lines);
    }

    /// `step(dtime)`: age recent messages and delete older than 60 s.
    pub fn step(&mut self, dtime: f32) {
        self.recent_buffer.step(dtime);
        self.recent_buffer.delete_by_age(60.0);
        // no need to age messages in anything but the recent buffer
    }

    /// `scroll(rows)`
    pub fn scroll(&mut self, rows: i32) {
        self.console_buffer.scroll(rows);
    }

    /// `scrollPageDown()`
    pub fn scroll_page_down(&mut self) {
        let rows = self.console_buffer.get_rows() as i32;
        self.console_buffer.scroll(rows);
    }

    /// `scrollPageUp()`
    pub fn scroll_page_up(&mut self) {
        let rows = -(self.console_buffer.get_rows() as i32);
        self.console_buffer.scroll(rows);
    }
}

impl Default for ChatBackend {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// ChatMessage (chatmessage.h) + wire codec (server.cpp SendChatMessage /
// clientpackethandler.cpp handleCommand_ChatMessage, v=1)
// ---------------------------------------------------------------------------

/// `ChatMessageType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ChatMessageType {
    Raw = 0,
    Normal = 1,
    Announce = 2,
    System = 3,
}

pub const CHATMESSAGE_TYPE_MAX: u8 = 4;

/// `ChatMessage`
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub message_type: ChatMessageType,
    pub message: WString,
    pub sender: WString,
    /// `std::time_t`
    pub timestamp: u64,
}

impl ChatMessage {
    /// `ChatMessage(m)`
    pub fn new(message: WString) -> Self {
        ChatMessage {
            message_type: ChatMessageType::Raw,
            message,
            sender: WString::new(),
            timestamp: now_secs(),
        }
    }

    /// `ChatMessage(t, m, s, ts)`
    pub fn with_type(
        message_type: ChatMessageType,
        message: WString,
        sender: WString,
        timestamp: u64,
    ) -> Self {
        ChatMessage { message_type, message, sender, timestamp }
    }

    /// `Server::SendChatMessage()` packet body (without the command header):
    /// u8 version=1, u8 type, wstring sender, wstring message, u64 timestamp.
    pub fn serialize(&self, pkt: &mut NetworkPacket) -> PacketResult<()> {
        pkt.put_u8(1);
        pkt.put_u8(self.message_type as u8);
        put_wstring(pkt, &self.sender)?;
        put_wstring(pkt, &self.message)?;
        pkt.put_u64(self.timestamp);
        Ok(())
    }

    /// `Client::handleCommand_ChatMessage()` parse: returns `None` for a bad
    /// version or out-of-range type (upstream drops the message).
    pub fn deserialize(pkt: &mut NetworkPacket) -> PacketResult<Option<ChatMessage>> {
        let version = pkt.get_u8()?;
        let message_type = pkt.get_u8()?;

        if version != 1 || message_type >= CHATMESSAGE_TYPE_MAX {
            return Ok(None);
        }

        let sender = get_wstring(pkt)?;
        let message = get_wstring(pkt)?;
        let timestamp = pkt.get_u64()?;

        let message_type = match message_type {
            0 => ChatMessageType::Raw,
            1 => ChatMessageType::Normal,
            2 => ChatMessageType::Announce,
            3 => ChatMessageType::System,
            _ => return Ok(None),
        };

        Ok(Some(ChatMessage { message_type, message, sender, timestamp }))
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Wire codec for wide strings (NetworkPacket operator<</>> std::wstring)
// ---------------------------------------------------------------------------

/// `NetworkPacket::operator<<(std::wstring_view)` with the
/// surrogate-pair encoding (as on builds where `wchar_t` is 2 bytes).
pub fn put_wstring(pkt: &mut NetworkPacket, src: &[u32]) -> PacketResult<()> {
    // Encode first so the length header is correct from the start.
    let mut units: Vec<u16> = Vec::with_capacity(src.len());
    for &c in src {
        if c > 0xFFFF {
            let n = c - 0x1_0000;
            units.push(0xD800 | ((n >> 10) as u16));
            units.push(0xDC00 | ((n & 0x3FF) as u16));
        } else {
            units.push(c as u16);
        }
    }
    if units.len() > WIDE_STRING_MAX_LEN {
        return Err(PacketError("String too long".into()));
    }
    pkt.put_u16(units.len() as u16);
    for u in units {
        pkt.put_u16(u);
    }
    Ok(())
}

/// `NetworkPacket::operator>>(std::wstring)`: u16 length, then u16 code
/// units, combining surrogate pairs.
pub fn get_wstring(pkt: &mut NetworkPacket) -> PacketResult<WString> {
    let str_len = pkt.get_u16()?;
    let mut dst: WString = Vec::with_capacity(str_len as usize);
    if str_len == 0 {
        return Ok(dst);
    }
    let mut i = 0;
    while i < str_len {
        let c = pkt.get_u16()?;
        i += 1;
        if (0xD800..0xDC00).contains(&c) && i < str_len {
            let c2 = pkt.get_u16()?;
            i += 1;
            let c = 0x1_0000 + (((c & 0x3FF) as u32) << 10 | (c2 & 0x3FF) as u32);
            dst.push(c);
        } else {
            dst.push(c as u32);
        }
    }
    Ok(dst)
}

// ---------------------------------------------------------------------------
// MutexedQueue (util/container.h slice) + ChatEvent / ChatInterface
// (chat_interface.h)
// ---------------------------------------------------------------------------

/// Port of `MutexedQueue<T>`: mutex-guarded FIFO. Upstream `pop_front`
/// blocks on an empty queue; here `pop_front` returns `None` instead (the
/// single-threaded step-driven port never blocks).
#[derive(Debug, Default)]
pub struct MutexedQueue<T> {
    queue: Mutex<VecDeque<T>>,
}

impl<T> MutexedQueue<T> {
    pub fn new() -> Self {
        MutexedQueue { queue: Mutex::new(VecDeque::new()) }
    }

    /// `push_back(item)`
    pub fn push_back(&self, item: T) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(item);
        }
    }

    /// `pop_front()`: `None` when empty (upstream blocks).
    pub fn pop_front(&self) -> Option<T> {
        self.queue.lock().ok()?.pop_front()
    }

    /// `empty()`
    pub fn empty(&self) -> bool {
        self.queue.lock().map(|q| q.is_empty()).unwrap_or(true)
    }

    /// `size()`
    pub fn size(&self) -> usize {
        self.queue.lock().map(|q| q.len()).unwrap_or(0)
    }

    /// `clear()`
    pub fn clear(&self) {
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
        }
    }

    /// Direct lock over the underlying deque (for tests/draining).
    pub fn lock(&self) -> MutexGuard<'_, VecDeque<T>> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// `ChatEventType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatEventType {
    Chat,
    NickAdd,
    NickRemove,
    TimeInfo,
}

/// Port of the `ChatEvent` class hierarchy as a Rust enum.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatEvent {
    /// `ChatEventChat` (CET_CHAT)
    Chat { nick: String, evt_msg: WString },
    /// `ChatEventNick` with CET_NICK_ADD
    NickAdd { nick: String },
    /// `ChatEventNick` with CET_NICK_REMOVE
    NickRemove { nick: String },
    /// `ChatEventTimeInfo` (CET_TIME_INFO)
    TimeInfo { game_time: u64, time: u32 },
}

impl ChatEvent {
    pub fn event_type(&self) -> ChatEventType {
        match self {
            ChatEvent::Chat { .. } => ChatEventType::Chat,
            ChatEvent::NickAdd { .. } => ChatEventType::NickAdd,
            ChatEvent::NickRemove { .. } => ChatEventType::NickRemove,
            ChatEvent::TimeInfo { .. } => ChatEventType::TimeInfo,
        }
    }
}

/// `ChatInterface`: command_queue (chat backend --> server),
/// outgoing_queue (server --> chat backend).
#[derive(Debug)]
pub struct ChatInterface {
    pub command_queue: MutexedQueue<ChatEvent>,
    pub outgoing_queue: MutexedQueue<ChatEvent>,
}

impl ChatInterface {
    pub fn new() -> Self {
        ChatInterface {
            command_queue: MutexedQueue::new(),
            outgoing_queue: MutexedQueue::new(),
        }
    }
}

impl Default for ChatInterface {
    fn default() -> Self {
        Self::new()
    }
}
