//! Behavior tests for the `chat` module port (`src/chat.{h,cpp}`,
//! `chatmessage.h`, `chat_interface.h`) and `modchannels.{h,cpp}`.
//!
//! Upstream `unittest/test_chat.cpp` / `test_modchannels.cpp` are not part of
//! this snapshot, so these are written per the header/impl contracts.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use luanti_net::chat::{
    ChatBackend, ChatBuffer, ChatEventType, ChatFormattedFragment, ChatInterface, ChatMessage,
    ChatMessageType, ChatPrompt, CursorOp, CursorOpDir, CursorOpScope, EnrichedString,
    WeblinkSettings, CHATMESSAGE_TYPE_MAX,
};
use luanti_net::modchannels::{ModChannelMgr, ModChannelState};
use luanti_net::serverpackets::NetworkPacket;
use luanti_util::string::utf8_to_wide;

fn w(s: &str) -> Vec<u32> {
    utf8_to_wide(s)
}

fn ws(s: &str) -> EnrichedString {
    EnrichedString::plain(&w(s))
}

/// Concatenate the plain text of a formatted line (for wrap assertions).
fn line_text(buf: &ChatBuffer, row: u32) -> String {
    let f = buf.get_formatted_line(row);
    let mut out = String::new();
    for frag in &f.fragments {
        out.push_str(&luanti_util::string::wide_to_utf8(frag.text.get_string()));
    }
    out
}

fn fmt_lines(name: &str, text: &str, cols: u32) -> Vec<String> {
    let line = luanti_net::chat::ChatLine::new(ws(name), ws(text));
    let buf = ChatBuffer::new(100);
    let mut dest = Vec::new();
    buf.format_chat_line(&line, cols, &mut dest);
    dest.iter()
        .map(|l| {
            l.fragments
                .iter()
                .map(|f| luanti_util::string::wide_to_utf8(f.text.get_string()))
                .collect::<String>()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// ChatBuffer basics: scrollback / aging / modification flag
// ---------------------------------------------------------------------------

#[test]
fn scrollback_drops_oldest() {
    let mut buf = ChatBuffer::new(3);
    for i in 0..5 {
        buf.add_line(ws("p"), ws(&format!("msg{}", i)));
    }
    assert_eq!(buf.get_line_count(), 3);
    // Oldest two dropped
    assert_eq!(luanti_util::string::wide_to_utf8(buf.get_line(0).text.get_string()), "msg2");
    assert_eq!(luanti_util::string::wide_to_utf8(buf.get_line(2).text.get_string()), "msg4");
    assert!(buf.get_lines_modified());
    buf.reset_lines_modified();
    assert!(!buf.get_lines_modified());
}

#[test]
fn scrollback_minimum_is_one() {
    let mut buf = ChatBuffer::new(0);
    buf.add_line(ws(""), ws("a"));
    buf.add_line(ws(""), ws("b"));
    assert_eq!(buf.get_line_count(), 1);
    assert_eq!(luanti_util::string::wide_to_utf8(buf.get_line(0).text.get_string()), "b");
}

#[test]
fn step_ages_lines_and_delete_by_age() {
    let mut buf = ChatBuffer::new(10);
    buf.add_line(ws(""), ws("old"));
    buf.step(100.0);
    buf.add_line(ws(""), ws("new"));
    // aging applies to all lines including later adds
    buf.step(1.0);
    assert!(buf.get_line(0).age > 100.0);
    assert!(buf.get_line(1).age > 0.0 && buf.get_line(1).age < 2.0);
    buf.delete_by_age(50.0);
    assert_eq!(buf.get_line_count(), 1);
    assert_eq!(luanti_util::string::wide_to_utf8(buf.get_line(0).text.get_string()), "new");
}

#[test]
fn delete_oldest_and_clear() {
    let mut buf = ChatBuffer::new(10);
    buf.add_line(ws(""), ws("a"));
    buf.add_line(ws(""), ws("b"));
    buf.delete_oldest(1);
    assert_eq!(buf.get_line_count(), 1);
    assert!(buf.get_lines_modified());
    buf.clear();
    assert_eq!(buf.get_line_count(), 0);
    assert_eq!(buf.get_rows(), 0);
}

#[test]
fn resize_trims_scrollback() {
    let mut buf = ChatBuffer::new(10);
    for i in 0..10 {
        buf.add_line(ws(""), ws(&format!("m{}", i)));
    }
    buf.resize(4);
    assert_eq!(buf.get_line_count(), 4);
    assert_eq!(luanti_util::string::wide_to_utf8(buf.get_line(0).text.get_string()), "m6");
}

// ---------------------------------------------------------------------------
// formatChatLine: wrapping, hanging indent, weblinks
// ---------------------------------------------------------------------------

#[test]
fn server_message_no_indent() {
    let lines = fmt_lines("", "hello", 20);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0], "hello");
}

#[test]
fn sender_name_produces_prefix_fragment_and_hanging_indent() {
    let lines = fmt_lines("foo", "hi there", 20);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0], "<foo> hi there");
}

#[test]
fn word_wrap_wraps_at_spaces() {
    let lines = fmt_lines("", "aaaa bb cccc dd", 10);
    // Wrap prefers word boundaries; trailing spaces excluded from overflow
    assert!(lines.len() >= 2);
    assert!(lines.iter().all(|l| l.len() <= 10));
    assert_eq!(lines.concat(), "aaaa bb cccc dd");
}

#[test]
fn long_word_is_force_split() {
    let lines = fmt_lines("", "aaaaaaaaaaaaaaaaaaaa", 10);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "aaaaaaaaaa");
    assert_eq!(lines[1], "aaaaaaaaaa");
}

#[test]
fn continuation_lines_use_hanging_indent() {
    // name length 3 + 3 = 6 columns indent; continuation lines start with
    // 6 blank columns (a fragment at column 6 with empty prefix)
    let lines = fmt_lines("foo", "aa bb cc dd ee ff gg hh", 12);
    assert!(lines.len() > 1);
    assert_eq!(lines[0], "<foo> aa bb ");
    // second line begins at the hanging indent column 6
    let buf = ChatBuffer::new(10);
    let mut dest = Vec::new();
    buf.format_chat_line(&luanti_net::chat::ChatLine::new(ws("foo"), ws("aa bb cc dd ee ff gg hh")), 12, &mut dest);
    assert_eq!(dest[1].fragments[0].column, 6);
}

#[test]
fn very_long_name_uses_indent_two() {
    // 16-char name: name+3=19 > cols/2=9 for cols=18 -> indent 2, wraps
    let lines = fmt_lines("abcdefghijklmnop", "x", 18);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "<abcdefghijklmnop>");
    // second line starts at the hanging-indent column 2
    let buf = ChatBuffer::new(10);
    let mut dest = Vec::new();
    buf.format_chat_line(
        &luanti_net::chat::ChatLine::new(ws("abcdefghijklmnop"), ws("x")),
        18,
        &mut dest,
    );
    assert_eq!(dest[1].fragments[0].column, 2);
}

#[test]
fn indentation_at_least_cols_returns_nothing() {
    // indent 2 >= cols 2 (name+3=5 > cols/2=1) -> 0 lines (window too narrow)
    let lines = fmt_lines("fo", "hello", 2);
    assert!(lines.is_empty());
}

#[test]
fn format_chat_line_returns_line_count() {
    let line = luanti_net::chat::ChatLine::new(ws(""), ws("hello"));
    let buf = ChatBuffer::new(10);
    let mut dest = Vec::new();
    assert_eq!(buf.format_chat_line(&line, 20, &mut dest), 1);
    let long = luanti_net::chat::ChatLine::new(ws(""), ws("0123456789012345"));
    assert_eq!(buf.format_chat_line(&long, 10, &mut dest), 2);
}

#[test]
fn weblink_fragment_gets_weblink_and_color() {
    let buf = ChatBuffer::with_weblinks(10, Some(WeblinkSettings { color: 0xFF0000FF }));
    let line = luanti_net::chat::ChatLine::new(ws(""), ws("see http://example.com now"));
    let mut dest = Vec::new();
    buf.format_chat_line(&line, 40, &mut dest);
    let all: Vec<&ChatFormattedFragment> =
        dest.iter().flat_map(|l| l.fragments.iter()).collect();
    let link = all.iter().find(|f| f.weblink.contains("http://")).expect("weblink frag");
    assert!(link.weblink.starts_with("http://example.com"));
    // trailing punctuation stripped from the weblink text
    assert!(luanti_util::string::wide_to_utf8(link.text.get_string()).ends_with("example.com"));
    // color override applied via the default color (chars carry no per-char
    // color, exactly like upstream `EnrichedString(getString())`)
    assert!(link.text.get_colors().is_empty());
    assert_eq!(link.text.get_default_color(), 0xFF0000FF);
}

#[test]
fn weblink_disabled_has_no_weblinks() {
    let buf = ChatBuffer::new(10);
    let line = luanti_net::chat::ChatLine::new(ws(""), ws("see http://example.com now"));
    let mut dest = Vec::new();
    buf.format_chat_line(&line, 40, &mut dest);
    assert!(dest
        .iter()
        .flat_map(|l| l.fragments.iter())
        .all(|f| f.weblink.is_empty()));
}

// ---------------------------------------------------------------------------
// reformat + scroll restore
// ---------------------------------------------------------------------------

#[test]
fn reformat_sets_rows_and_formats() {
    let mut buf = ChatBuffer::new(10);
    for i in 0..8 {
        buf.add_line(ws(""), ws(&format!("line {}", i)));
    }
    buf.reformat(20, 10);
    assert_eq!(buf.get_rows(), 10);
    // bottom scroll: formatted (8) < rows (10) -> bottom is negative,
    // matching upstream getBottomScrollPos()
    assert_eq!(buf.get_scroll_position(), -2);
    // each chat line formatted onto exactly one row (short lines)
    assert_eq!(buf.get_bottom_scroll_pos(), -2);
    assert_eq!(line_text(&buf, 2), "line 0");
}

#[test]
fn reformat_restores_scrolled_position_in_unformatted_lines() {
    let mut buf = ChatBuffer::new(20);
    for i in 0..10 {
        buf.add_line(ws(""), ws(&format!("line {}", i)));
    }
    buf.reformat(20, 5);
    // scroll up by 3 rows
    buf.scroll(-3);
    let before = buf.get_scroll_position();
    assert_eq!(before, 2); // bottom 5, minus 3
    // shrink width -> reformat everything, scroll restore stays on "line 2"
    buf.reformat(15, 5);
    assert_eq!(line_text(&buf, 0), "line 2");
}

#[test]
fn reformat_to_zero_clears() {
    let mut buf = ChatBuffer::new(10);
    buf.add_line(ws(""), ws("a"));
    buf.reformat(10, 5);
    assert_eq!(buf.get_rows(), 5);
    buf.reformat(0, 0);
    assert_eq!(buf.get_rows(), 0);
    assert!(buf.get_formatted_line(0).fragments.is_empty());
}

#[test]
fn add_line_while_formatted_keeps_scroll_at_bottom() {
    let mut buf = ChatBuffer::new(20);
    buf.reformat(20, 5);
    for i in 0..10 {
        buf.add_line(ws(""), ws(&format!("line {}", i)));
    }
    assert_eq!(line_text(&buf, 0), "line 5");
}

#[test]
fn scroll_clamps_to_top_and_bottom() {
    let mut buf = ChatBuffer::new(20);
    for i in 0..10 {
        buf.add_line(ws(""), ws(&format!("line {}", i)));
    }
    buf.reformat(20, 5);
    buf.scroll(100);
    // positive scroll moves toward the bottom (oldest lines, "scroll up")
    assert_eq!(buf.get_scroll_position(), buf.get_bottom_scroll_pos());
    buf.scroll(-100);
    assert_eq!(buf.get_scroll_position(), buf.get_top_scroll_pos());
    buf.scroll_absolute(3);
    assert_eq!(buf.get_scroll_position(), 3);
    buf.scroll_bottom();
    assert_eq!(buf.get_scroll_position(), buf.get_bottom_scroll_pos());
}

#[test]
fn get_formatted_line_out_of_range_is_empty() {
    let mut buf = ChatBuffer::new(5);
    buf.add_line(ws(""), ws("a"));
    buf.reformat(10, 2);
    assert!(buf.get_formatted_line(100).fragments.is_empty());
    // and it is the "first" empty line sentinel
    // (upstream: m_empty_formatted_line.first = true)
}

// ---------------------------------------------------------------------------
// ChatPrompt: input, navigation, history dedup, selection, visible portion
// ---------------------------------------------------------------------------

fn prompt() -> ChatPrompt {
    ChatPrompt::new(&w("]"), 100)
}

#[test]
fn prompt_input_and_clear() {
    let mut p = prompt();
    p.input(&w("abc"));
    p.input_char('d' as u32);
    assert_eq!(p.get_line(), w("abcd"));
    p.reformat(80);
    assert_eq!(p.get_visible_cursor_position() as usize, p.get_line().len() + 1);
    p.clear();
    assert_eq!(p.get_line(), w(""));
}

#[test]
fn prompt_replace_returns_old_line() {
    let mut p = prompt();
    p.input(&w("hello"));
    let old = p.replace(&w("world"));
    assert_eq!(old, w("hello"));
    assert_eq!(p.get_line(), w("world"));
    p.reformat(80);
    assert_eq!(p.get_visible_cursor_position() as usize, p.get_line().len() + 1);
}

#[test]
fn cursor_ops_char_word_line() {
    let mut p = prompt();
    p.input(&w("foo bar baz"));
    p.reformat(80);
    // to end
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    assert_eq!(p.get_visible_cursor_position() as usize, p.get_line().len() + 1);
    // word left twice -> start of "bar" (visible cursor = cursor + prompt)
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Word);
    assert_eq!(p.get_visible_cursor_position(), 9); // after "bar"
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Word);
    assert_eq!(p.get_visible_cursor_position(), 5); // after "foo "
    // char left/right
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Character);
    assert_eq!(p.get_visible_cursor_position(), 4);
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Character);
    assert_eq!(p.get_visible_cursor_position(), 5);
    // word right -> end of "bar"
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Word);
    assert_eq!(p.get_visible_cursor_position(), 9);
    // clamped at ends
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Character);
    assert_eq!(p.get_visible_cursor_position(), 10);
}

#[test]
fn cursor_select_and_delete_selection() {
    let mut p = prompt();
    p.input(&w("hello"));
    p.cursor_operation(CursorOp::Select, CursorOpDir::Left, CursorOpScope::Word);
    assert_eq!(p.get_cursor_length(), 5);
    assert_eq!(p.get_selection(), w("hello"));
    p.cursor_operation(CursorOp::Delete, CursorOpDir::Left, CursorOpScope::Character);
    assert_eq!(p.get_line(), w(""));
    assert_eq!(p.get_cursor_length(), 0);
}

#[test]
fn cursor_delete_word_left() {
    let mut p = prompt();
    p.input(&w("foo bar"));
    p.cursor_operation(CursorOp::Delete, CursorOpDir::Left, CursorOpScope::Word);
    assert_eq!(p.get_line(), w("foo "));
}

#[test]
fn select_line_selects_all() {
    let mut p = prompt();
    p.input(&w("abcdef"));
    p.cursor_operation(CursorOp::Select, CursorOpDir::Right, CursorOpScope::Line);
    assert_eq!(p.get_cursor_length(), 6);
    assert_eq!(p.get_selection(), w("abcdef"));
}

#[test]
fn history_prev_next_and_edit_restore() {
    let mut p = prompt();
    p.add_to_history(&w("first"));
    p.add_to_history(&w("second"));
    assert_eq!(p.get_line(), w(""));
    p.history_prev();
    assert_eq!(p.get_line(), w("second"));
    p.history_prev();
    assert_eq!(p.get_line(), w("first"));
    p.history_prev(); // clamped
    assert_eq!(p.get_line(), w("first"));
    // edit a history entry, then navigate away and back
    p.clear();
    p.input(&w("first-edited"));
    p.history_next();
    assert_eq!(p.get_line(), w("second"));
    p.history_prev();
    // restored to the edited version while browsing
    assert_eq!(p.get_line(), w("first-edited"));
    p.history_next();
    p.history_next();
    assert_eq!(p.get_line(), w(""));
}

#[test]
fn add_to_history_dedups_consecutive() {
    let mut p = prompt();
    p.add_to_history(&w("dup"));
    p.add_to_history(&w("dup"));
    p.add_to_history(&w("other"));
    p.add_to_history(&w("dup"));
    // Upstream quirk: re-adding a non-consecutive duplicate moves it to the
    // end and drops the older copy -> history is [other, dup]
    p.history_prev();
    assert_eq!(p.get_line(), w("dup"));
    p.history_prev();
    assert_eq!(p.get_line(), w("other"));
    p.history_prev();
    assert_eq!(p.get_line(), w("other")); // clamped: only 2 entries
}

#[test]
fn add_to_history_removes_older_duplicates() {
    let mut p = prompt();
    p.add_to_history(&w("a"));
    p.add_to_history(&w("b"));
    p.add_to_history(&w("a"));
    // "a" re-added: older duplicate removed, order is b, a
    p.history_prev();
    assert_eq!(p.get_line(), w("a"));
    p.history_prev();
    assert_eq!(p.get_line(), w("b"));
    p.history_prev();
    assert_eq!(p.get_line(), w("b"));
}

#[test]
fn history_limit_evicts_oldest() {
    let mut p = ChatPrompt::new(&w("]"), 2);
    p.add_to_history(&w("one"));
    p.add_to_history(&w("two"));
    p.add_to_history(&w("three"));
    p.history_prev();
    assert_eq!(p.get_line(), w("three"));
    p.history_prev();
    assert_eq!(p.get_line(), w("two"));
    p.history_prev();
    assert_eq!(p.get_line(), w("two")); // "one" evicted
}

#[test]
fn empty_lines_not_added_to_history() {
    let mut p = prompt();
    p.add_to_history(&w(""));
    p.history_prev();
    assert_eq!(p.get_line(), w(""));
    // no entries: prev is a no-op
    assert_eq!(p.get_line(), w(""));
}

#[test]
fn add_to_history_restores_edited_entry_and_dedups() {
    // Upstream quirk: submitting an *edited* history entry restores the
    // saved original and removes duplicates of the original.
    let mut p = prompt();
    p.add_to_history(&w("orig"));
    p.add_to_history(&w("middle"));
    p.history_prev(); // at "middle"... go back once more
    p.history_prev(); // at "orig"
    p.clear();
    p.input(&w("edited"));
    p.add_to_history(&w("edited"));
    // The entry was restored to "orig", then "edited" was appended;
    // "orig" appears once in history.
    p.history_prev();
    assert_eq!(p.get_line(), w("edited"));
    p.history_prev();
    assert_eq!(p.get_line(), w("middle"));
    p.history_prev();
    assert_eq!(p.get_line(), w("orig"));
    p.history_prev();
    assert_eq!(p.get_line(), w("orig")); // no duplicate before it
}

#[test]
fn visible_portion_scrolls_window() {
    let mut p = prompt();
    p.reformat(10);
    p.input(&w("short"));
    assert_eq!(p.get_visible_portion(), w("]short"));
    p.replace(&w("0123456789abcdef"));
    // cursor at end; window shows the tail (cols = 10 - 1 for the prompt)
    let vis = p.get_visible_portion();
    assert_eq!(vis[0], ']' as u32);
    assert_eq!(vis.len(), 9);
    assert_eq!(luanti_util::string::wide_to_utf8(&vis), "]89abcdef");
    // move cursor to start: window shows the head
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Line);
    assert_eq!(luanti_util::string::wide_to_utf8(&p.get_visible_portion()), "]012345678");
    assert_eq!(p.get_visible_cursor_position(), 1);
}

#[test]
fn prompt_reformat_narrow_shows_only_cursor() {
    let mut p = prompt();
    p.input(&w("abcdef"));
    p.reformat(3); // cols <= prompt length + 1: m_cols = 2
    // window shows the tail around the cursor
    assert_eq!(p.get_visible_portion(), w("]f"));
    assert_eq!(p.get_visible_cursor_position(), 2);
}

// ---------------------------------------------------------------------------
// Nick completion (prefix, case-insensitive, Option<&mut ChatBuffer>)
// ---------------------------------------------------------------------------

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn nick_completion_single_appends_space_or_colon() {
    let mut p = prompt();
    p.input(&w("hello Foo"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    let mut buf = ChatBuffer::new(10);
    p.nick_completion(&names(&["Foo", "Bar"]), Some(&mut buf));
    assert_eq!(p.get_line(), w("hello Foo "));
    // whole line is a nick -> ": "
    p.clear();
    p.input(&w("Foo"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    p.nick_completion(&names(&["Foo"]), Some(&mut buf));
    assert_eq!(p.get_line(), w("Foo: "));
}

#[test]
fn nick_completion_uses_common_prefix() {
    let mut p = prompt();
    p.input(&w("hello Foo"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    let mut buf = ChatBuffer::new(10);
    p.nick_completion(&names(&["Foobar", "Foobaz"]), Some(&mut buf));
    // common prefix beyond "Foo" is "Fooba" (first difference at 'r'/'z')
    assert_eq!(p.get_line(), w("hello Fooba"));
    // cursor sits after the completed prefix
    p.reformat(80);
    assert_eq!(p.get_visible_cursor_position() as usize, p.get_line().len() + 1);
}

#[test]
fn nick_completion_common_prefix_extends() {
    let mut p = prompt();
    p.input(&w("hello Fo"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    let mut buf = ChatBuffer::new(10);
    p.nick_completion(&names(&["Foobar", "Foocar"]), Some(&mut buf));
    assert_eq!(p.get_line(), w("hello Foo"));
}

#[test]
fn nick_completion_ambiguous_lists_options_in_buffer() {
    let mut p = prompt();
    p.input(&w("hi Ba"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    let mut buf = ChatBuffer::new(10);
    // Common prefix "Ba" == typed prefix -> ambiguous, options listed
    p.nick_completion(&names(&["Bar", "Baz"]), Some(&mut buf));
    assert_eq!(buf.get_line_count(), 1);
    let last = buf.get_line(buf.get_line_count() - 1);
    let text = luanti_util::string::wide_to_utf8(last.text.get_string());
    assert!(text.contains("Player names: Bar, Baz"), "got: {}", text);
}

#[test]
fn nick_completion_no_match_is_noop() {
    let mut p = prompt();
    p.input(&w("hello Zz"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    let mut buf = ChatBuffer::new(10);
    p.nick_completion(&names(&["Foo"]), Some(&mut buf));
    assert_eq!(p.get_line(), w("hello Zz"));
}

#[test]
fn nick_completion_mid_word_uses_cursor_context() {
    let mut p = prompt();
    // "foo Myth bar", cursor right after "My" is completed around the word
    // the cursor sits in (or at)
    p.input(&w("foo My bar"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Word);
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Character);
    p.cursor_operation(CursorOp::Move, CursorOpDir::Left, CursorOpScope::Character);
    // cursor between "My" and ' ' -> prefix "My"
    let mut buf = ChatBuffer::new(10);
    p.nick_completion(&names(&["Myth"]), Some(&mut buf));
    assert_eq!(p.get_line(), w("foo Myth bar"));
    p.reformat(80);
    assert_eq!(p.get_visible_cursor_position(), 9);
}

#[test]
fn nick_completion_case_insensitive_prefix() {
    let mut p = prompt();
    p.input(&w("hello foobar"));
    p.cursor_operation(CursorOp::Move, CursorOpDir::Right, CursorOpScope::Line);
    let mut buf = ChatBuffer::new(10);
    p.nick_completion(&names(&["FooBar"]), Some(&mut buf));
    // completion matches case-insensitively; typed prefix extended to full nick
    assert_eq!(p.get_line(), w("hello FooBar "));
}

// ---------------------------------------------------------------------------
// ChatBackend
// ---------------------------------------------------------------------------

#[test]
fn backend_add_message_splits_multiline() {
    let mut b = ChatBackend::new();
    b.add_message(&w("p"), w("one\ntwo\nthree"));
    assert_eq!(b.get_console_buffer().get_line_count(), 3);
    assert_eq!(b.get_recent_buffer().get_line_count(), 3);
}

#[test]
fn backend_add_unparsed_message_parses_name() {
    let mut b = ChatBackend::new();
    b.add_unparsed_message(&w("<foo> hello"));
    assert_eq!(b.get_console_buffer().get_line_count(), 1);
    let line = b.get_console_buffer().get_line(0);
    assert_eq!(luanti_util::string::wide_to_utf8(line.name.get_string()), "foo");
    assert_eq!(luanti_util::string::wide_to_utf8(line.text.get_string()), "hello");
    // unparsable -> server message
    b.add_unparsed_message(&w("plain notice"));
    let line = b.get_console_buffer().get_line(1);
    assert!(line.name.is_empty());
    assert_eq!(luanti_util::string::wide_to_utf8(line.text.get_string()), "plain notice");
}

#[test]
fn backend_recent_chat_format() {
    let mut b = ChatBackend::new();
    b.add_message(&w("foo"), w("hi"));
    b.add_message(&w(""), w("srv"));
    let s = luanti_util::string::wide_to_utf8(b.get_recent_chat().get_string());
    assert_eq!(s, "<foo> hi\nsrv");
    b.clear_recent_chat();
    assert!(b.get_recent_chat().is_empty());
}

#[test]
fn backend_step_deletes_aged_recent_messages() {
    let mut b = ChatBackend::new();
    b.add_message(&w("p"), w("msg"));
    b.step(61.0);
    assert_eq!(b.get_recent_buffer().get_line_count(), 0);
    // console buffer not aged
    assert_eq!(b.get_console_buffer().get_line_count(), 1);
}

#[test]
fn backend_apply_settings_clamps() {
    let mut b = ChatBackend::new();
    for _ in 0..30 {
        b.add_message(&w("p"), w("x"));
    }
    assert_eq!(b.get_recent_buffer().get_line_count(), 6); // default buffer
    b.apply_settings(5);
    assert_eq!(b.get_recent_buffer().get_line_count(), 5);
    // Growing the scrollback cannot resurrect dropped lines
    b.apply_settings(1000);
    assert_eq!(b.get_recent_buffer().get_line_count(), 5);
    b.apply_settings(1);
    assert_eq!(b.get_recent_buffer().get_line_count(), 2);
}

#[test]
fn backend_reformat_reaches_prompt() {
    let mut b = ChatBackend::new();
    b.add_message(&w(""), w("hello world"));
    b.reformat(10, 5);
    assert_eq!(b.get_console_buffer().get_rows(), 5);
    let prompt = b.get_prompt();
    assert!(prompt.get_visible_portion().len() <= 10);
}

#[test]
fn backend_scroll_pages() {
    let mut b = ChatBackend::new();
    for i in 0..20 {
        b.add_message(&w(""), w(&format!("m{}", i)));
    }
    b.reformat(10, 4);
    let bottom = b.get_console_buffer().get_bottom_scroll_pos();
    b.scroll_page_up();
    assert_eq!(b.get_console_buffer().get_scroll_position(), bottom - 4);
    b.scroll_page_down();
    assert_eq!(b.get_console_buffer().get_scroll_position(), bottom);
}

// ---------------------------------------------------------------------------
// ChatMessage wire codec (v=1 over NetworkPacket, u16 code units)
// ---------------------------------------------------------------------------

#[test]
fn chat_message_wire_roundtrip() {
    let msg = ChatMessage::with_type(
        ChatMessageType::Normal,
        w("hello world \u{1F600}"),
        w("player"),
        1234567890,
    );
    let mut pkt = NetworkPacket::new(0);
    msg.serialize(&mut pkt).unwrap();
    // NetworkPacket has a combined read/write offset, so parse a fresh copy
    let mut reader = reader_of(&pkt);
    let parsed = ChatMessage::deserialize(&mut reader).unwrap().unwrap();
    assert_eq!(parsed, msg);
    assert!(!reader.has_remaining_bytes());
}

/// A fresh read-side packet over the serialized payload (skips the u16
/// command the same way `put_raw_packet` does).
fn reader_of(pkt: &NetworkPacket) -> NetworkPacket {
    NetworkPacket::put_raw_packet(&pkt.old_forge_packet(), 0).unwrap()
}

#[test]
fn chat_message_wire_empty_fields() {
    let msg = ChatMessage::with_type(ChatMessageType::System, w(""), w(""), 42);
    let mut pkt = NetworkPacket::new(0);
    msg.serialize(&mut pkt).unwrap();
    let mut reader = reader_of(&pkt);
    let parsed = ChatMessage::deserialize(&mut reader).unwrap().unwrap();
    assert_eq!(parsed, msg);
}

#[test]
fn chat_message_wire_rejects_bad_version_and_type() {
    // corrupt version (2) -> dropped
    let mut pkt2 = NetworkPacket::new(0);
    pkt2.put_u8(2);
    pkt2.put_u8(ChatMessageType::Announce as u8);
    luanti_net::chat::put_wstring(&mut pkt2, &w("s")).unwrap();
    luanti_net::chat::put_wstring(&mut pkt2, &w("m")).unwrap();
    pkt2.put_u64(0);
    let mut r2 = reader_of(&pkt2);
    assert!(ChatMessage::deserialize(&mut r2).unwrap().is_none());

    let mut pkt3 = NetworkPacket::new(0);
    pkt3.put_u8(1);
    pkt3.put_u8(CHATMESSAGE_TYPE_MAX); // out-of-range type
    luanti_net::chat::put_wstring(&mut pkt3, &w("s")).unwrap();
    luanti_net::chat::put_wstring(&mut pkt3, &w("m")).unwrap();
    pkt3.put_u64(0);
    let mut r3 = reader_of(&pkt3);
    assert!(ChatMessage::deserialize(&mut r3).unwrap().is_none());
}

#[test]
fn chat_message_wire_bmp_roundtrip() {
    // u16 code units: chars above 0xFFFF encoded as surrogate pairs
    let msg = ChatMessage::with_type(ChatMessageType::Raw, w("a\u{10000}b"), w(""), 7);
    let mut pkt = NetworkPacket::new(0);
    msg.serialize(&mut pkt).unwrap();
    let mut reader = reader_of(&pkt);
    let parsed = ChatMessage::deserialize(&mut reader).unwrap().unwrap();
    assert_eq!(parsed.message, w("a\u{10000}b"));
}

// ---------------------------------------------------------------------------
// ChatInterface / MutexedQueue / ChatEvent
// ---------------------------------------------------------------------------

#[test]
fn chat_interface_queues() {
    let iface = ChatInterface::new();
    assert!(iface.command_queue.empty());
    iface.command_queue.push_back(luanti_net::chat::ChatEvent::Chat {
        nick: "p".into(),
        evt_msg: w("hi"),
    });
    iface.outgoing_queue.push_back(luanti_net::chat::ChatEvent::NickAdd {
        nick: "p".into(),
    });
    assert_eq!(iface.command_queue.size(), 1);
    assert_eq!(iface.outgoing_queue.size(), 1);
    let evt = iface.command_queue.pop_front();
    assert_eq!(evt.as_ref().map(|e| e.event_type()), Some(ChatEventType::Chat));
    assert!(iface.command_queue.empty());
    let evt = iface.outgoing_queue.pop_front();
    assert_eq!(evt.map(|e| e.event_type()), Some(ChatEventType::NickAdd));
}

// ---------------------------------------------------------------------------
// ModChannel / ModChannelMgr
// ---------------------------------------------------------------------------

#[test]
fn modchannel_consumer_register_remove() {
    let mut ch = luanti_net::modchannels::ModChannel::new("chan".into());
    assert!(ch.register_consumer(1));
    assert!(!ch.register_consumer(1)); // duplicate ignored
    assert!(ch.register_consumer(2));
    assert_eq!(ch.get_channel_peers(), &[1, 2]);
    assert!(ch.remove_consumer(1));
    assert!(!ch.remove_consumer(1)); // already gone
    assert_eq!(ch.get_channel_peers(), &[2]);
}

#[test]
fn modchannel_state_and_write() {
    let mut ch = luanti_net::modchannels::ModChannel::new("chan".into());
    assert!(!ch.can_write()); // INIT
    ch.set_state(ModChannelState::ReadWrite);
    assert!(ch.can_write());
    ch.set_state(ModChannelState::ReadOnly);
    assert!(!ch.can_write());
}

#[test]
fn mgr_join_leave_and_channel_lifecycle() {
    let mut mgr = ModChannelMgr::default();
    assert!(!mgr.channel_registered("chan"));
    assert!(mgr.join_channel("chan", 1, 0));
    assert!(mgr.channel_registered("chan"));
    assert!(!mgr.join_channel("chan", 1, 0)); // already joined
    assert!(mgr.join_channel("chan", 2, 0));
    assert_eq!(mgr.get_channel_peers("chan"), &[1, 2]);
    assert!(mgr.get_mod_channel("chan").is_some());
    // upstream: auto-registered channel is INIT -> cannot write
    assert!(!mgr.can_write_on_channel("chan"));
}

#[test]
fn mgr_join_failure_and_max_channels() {
    let mut mgr = ModChannelMgr::default();
    assert!(mgr.join_channel("c", 1, 2));
    assert!(mgr.join_channel("d", 1, 2));
    assert!(!mgr.join_channel("e", 1, 2)); // cap reached
    assert!(mgr.join_channel("e", 2, 2)); // other peer fine
    assert!(!mgr.join_channel("c", 1, 0)); // duplicate consumer
}

#[test]
fn mgr_leave_channel_removes_empty_channel() {
    let mut mgr = ModChannelMgr::default();
    mgr.register_channel("c");
    mgr.set_channel_state("c", ModChannelState::ReadWrite);
    mgr.join_channel("c", 5, 0);
    assert!(mgr.can_write_on_channel("c"));
    assert!(mgr.leave_channel("c", 5));
    assert!(!mgr.channel_registered("c")); // empty channel removed
    assert!(!mgr.leave_channel("c", 5)); // no longer registered
    assert!(!mgr.can_write_on_channel("c"));
    assert!(mgr.get_channel_peers("c").is_empty());
}

#[test]
fn mgr_channel_state() {
    let mut mgr = ModChannelMgr::default();
    assert!(!mgr.set_channel_state("nope", ModChannelState::ReadOnly));
    mgr.register_channel("c");
    assert!(mgr.set_channel_state("c", ModChannelState::ReadOnly));
    assert!(!mgr.can_write_on_channel("c"));
    // INIT is not settable via the manager (assert upstream); ReadOnly works
    assert!(mgr.set_channel_state("c", ModChannelState::ReadWrite));
    assert!(mgr.can_write_on_channel("c"));
}

#[test]
fn mgr_leave_all_channels() {
    let mut mgr = ModChannelMgr::default();
    mgr.join_channel("a", 1, 0);
    mgr.join_channel("b", 1, 0);
    mgr.join_channel("b", 2, 0);
    mgr.leave_all_channels(1);
    assert!(!mgr.channel_registered("a"));
    assert!(mgr.channel_registered("b")); // still has peer 2
    assert_eq!(mgr.get_channel_peers("b"), &[2]);
    // peer 1 can rejoin with fresh count
    assert!(mgr.join_channel("a", 1, 1));
    assert!(!mgr.join_channel("c", 1, 1));
}

#[test]
fn mgr_get_channel_peers_unknown_is_empty() {
    let mgr = ModChannelMgr::default();
    assert!(mgr.get_channel_peers("ghost").is_empty());
}
