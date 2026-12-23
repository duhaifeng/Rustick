//! 便签正文的 Markdown 子集：解析成可见文字与样式，再写回源文本。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListKind {
    #[default]
    None,
    Bullet,
    Number(u16),
    Todo { checked: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// 0 表示正文，1～6 表示标题级别。
    pub heading: u8,
    pub list: ListKind,
    /// 可见的列表前缀，例如 `• `、`1. `，写回源文本时换成 Markdown 标记。
    pub list_marker: bool,
    pub color: Option<[u8; 3]>,
    pub background: Option<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledChar {
    pub ch: char,
    pub style: Style,
    /// 该可见字符在源文本中的字符下标。
    pub src: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdView {
    pub visible: String,
    pub chars: Vec<StyledChar>,
}

pub fn parse(source: &str) -> MdView {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let heading = heading_prefix(&chars, i);
        let mut style = Style {
            heading: heading.0,
            ..Style::default()
        };
        i += heading.1;
        if heading.0 == 0 {
            if let Some((kind, prefix_len, marker)) = list_prefix(&chars, i) {
                style.list = kind;
                style.list_marker = true;
                for (offset, ch) in marker.chars().enumerate() {
                    out.push(StyledChar {
                        ch,
                        style,
                        src: i + offset.min(prefix_len.saturating_sub(1)),
                    });
                }
                style.list_marker = false;
                i += prefix_len;
            }
        }
        let line_end = chars[i..]
            .iter()
            .position(|ch| *ch == '\n')
            .map(|rel| i + rel)
            .unwrap_or(chars.len());
        parse_inline(&chars, &mut i, line_end, &mut style, &mut out);
        if i < chars.len() && chars[i] == '\n' {
            out.push(StyledChar {
                ch: '\n',
                style: Style::default(),
                src: i,
            });
            i += 1;
        }
    }
    MdView {
        visible: out.iter().map(|c| c.ch).collect(),
        chars: out,
    }
}

pub fn serialize(chars: &[StyledChar]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let line_end = chars[i..]
            .iter()
            .position(|c| c.ch == '\n')
            .map(|rel| i + rel)
            .unwrap_or(chars.len());
        let line = &chars[i..line_end];
        let heading = line.first().map(|c| c.style.heading).unwrap_or(0);
        let list = line
            .iter()
            .find(|c| !c.style.list_marker)
            .or_else(|| line.first())
            .map(|c| c.style.list)
            .unwrap_or(ListKind::None);
        let content: Vec<StyledChar> = line
            .iter()
            .filter(|c| !c.style.list_marker)
            .cloned()
            .collect();
        if heading > 0 {
            for _ in 0..heading {
                out.push('#');
            }
            out.push(' ');
        } else if list == ListKind::Bullet {
            out.push_str("- ");
        } else if let ListKind::Number(n) = list {
            out.push_str(&format!("{n}. "));
        } else if let ListKind::Todo { checked } = list {
            out.push_str(if checked { "- [x] " } else { "- [ ] " });
        } else if line.first().is_some_and(|c| c.ch == '#') {
            out.push('\\');
        } else if looks_like_list_line(line) {
            out.push('\\');
        }
        let inline = if heading > 0 || list != ListKind::None {
            content.as_slice()
        } else {
            line
        };
        serialize_inline(inline, &mut out);
        if line_end < chars.len() {
            out.push('\n');
            i = line_end + 1;
        } else {
            break;
        }
    }
    out
}

pub fn visible_text(source: &str) -> String {
    parse(source).visible
}

pub fn replace_visible(source: &str, new_visible: &str) -> String {
    let old = parse(source);
    if old.visible == new_visible {
        return source.to_string();
    }
    let old_chars: Vec<char> = old.visible.chars().collect();
    let new_chars: Vec<char> = new_visible.chars().collect();
    let mut prefix = 0;
    while prefix < old_chars.len()
        && prefix < new_chars.len()
        && old_chars[prefix] == new_chars[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_chars.len() - prefix
        && suffix < new_chars.len() - prefix
        && old_chars[old_chars.len() - 1 - suffix] == new_chars[new_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let deleted = old_chars.len() - prefix - suffix;
    let inserted = &new_chars[prefix..new_chars.len() - suffix];
    let inherit = if deleted > 0 {
        old.chars[prefix].style
    } else if prefix > 0 {
        old.chars[prefix - 1].style
    } else if prefix < old.chars.len() {
        old.chars[prefix].style
    } else {
        Style::default()
    };
    let insert_breaks_line = inserted.contains(&'\n');
    let mut next = Vec::new();
    next.extend_from_slice(&old.chars[..prefix]);
    let mut seen_break = false;
    for ch in inserted {
        let mut style = inherit;
        if *ch == '\n' {
            style = Style::default();
            seen_break = true;
        } else if seen_break {
            style.heading = 0;
            style.list = ListKind::None;
            style.list_marker = false;
        } else {
            style.list_marker = false;
        }
        next.push(StyledChar {
            ch: *ch,
            style,
            src: 0,
        });
    }
    for item in &old.chars[prefix + deleted..] {
        let mut item = item.clone();
        if insert_breaks_line && item.ch != '\n' {
            item.style.heading = 0;
            item.style.list = ListKind::None;
            item.style.list_marker = false;
        }
        next.push(item);
    }
    serialize(&next)
}

pub fn toggle_bold(source: &str, start: usize, end: usize) -> String {
    toggle_flag(source, start, end, |style| &mut style.bold)
}

pub fn toggle_italic(source: &str, start: usize, end: usize) -> String {
    toggle_flag(source, start, end, |style| &mut style.italic)
}

pub fn toggle_strike(source: &str, start: usize, end: usize) -> String {
    toggle_flag(source, start, end, |style| &mut style.strike)
}

pub fn set_color(source: &str, start: usize, end: usize, color: Option<[u8; 3]>) -> String {
    map_range(source, start, end, |style| style.color = color)
}

pub fn set_background(source: &str, start: usize, end: usize, color: Option<[u8; 3]>) -> String {
    map_range(source, start, end, |style| style.background = color)
}

pub fn toggle_unordered(source: &str, start: usize, end: usize) -> String {
    toggle_list(source, start, end, ListKind::Bullet)
}

pub fn toggle_ordered(source: &str, start: usize, end: usize) -> String {
    toggle_list(source, start, end, ListKind::Number(1))
}

pub fn toggle_todo(source: &str, start: usize, end: usize) -> String {
    toggle_list(source, start, end, ListKind::Todo { checked: false })
}

/// 光标在勾选框后面时，退格去掉本行勾选框。返回新文本和光标位置。
pub fn backspace_todo_marker(source: &str, visible_cursor: usize) -> Option<(String, usize)> {
    let mut view = parse(source);
    if visible_cursor == 0 || visible_cursor > view.chars.len() {
        return None;
    }
    let mut line_start = visible_cursor;
    while line_start > 0 && view.chars[line_start - 1].ch != '\n' {
        line_start -= 1;
    }
    let marker = view.chars.get(line_start)?;
    if !marker.style.list_marker || !matches!(marker.style.list, ListKind::Todo { .. }) {
        return None;
    }
    let marker_len = view.chars[line_start..]
        .iter()
        .take_while(|c| c.style.list_marker)
        .count();
    if visible_cursor > line_start + marker_len {
        return None;
    }
    view.chars.drain(line_start..line_start + marker_len);
    let mut i = line_start;
    while i < view.chars.len() && view.chars[i].ch != '\n' {
        view.chars[i].style.list = ListKind::None;
        view.chars[i].style.list_marker = false;
        i += 1;
    }
    Some((serialize(&view.chars), line_start))
}

/// 点在待办勾选框上时切换完成状态。点在正文上则不改。
pub fn toggle_todo_check(source: &str, visible_index: usize) -> Option<String> {
    let mut view = parse(source);
    let item = view.chars.get(visible_index)?;
    if !item.style.list_marker {
        return None;
    }
    let ListKind::Todo { checked } = item.style.list else {
        return None;
    };
    let mut line_start = visible_index;
    while line_start > 0 && view.chars[line_start - 1].ch != '\n' {
        line_start -= 1;
    }
    let line_end = view.chars[line_start..]
        .iter()
        .position(|c| c.ch == '\n')
        .map(|rel| line_start + rel)
        .unwrap_or(view.chars.len());
    let next = ListKind::Todo { checked: !checked };
    for item in &mut view.chars[line_start..line_end] {
        item.style.list = next;
        if item.style.list_marker {
            item.ch = if !checked { '☑' } else { '☐' };
        }
    }
    Some(serialize(&view.chars))
}

pub fn set_heading(source: &str, start: usize, end: usize, level: u8) -> String {
    let mut view = parse(source);
    if view.chars.is_empty() {
        return source.to_string();
    }
    let start = start.min(view.chars.len());
    let end = end.min(view.chars.len()).max(start);
    if start == end {
        return source.to_string();
    }
    let level = level.min(6);
    let mut line_start = 0;
    while line_start < view.chars.len() {
        let line_end = view.chars[line_start..]
            .iter()
            .position(|c| c.ch == '\n')
            .map(|rel| line_start + rel)
            .unwrap_or(view.chars.len());
        let overlaps = start < line_end.max(line_start + 1) && end > line_start;
        if overlaps {
            for item in &mut view.chars[line_start..line_end] {
                item.style.heading = level;
                if level > 0 {
                    item.style.list = ListKind::None;
                }
            }
        }
        line_start = if line_end < view.chars.len() {
            line_end + 1
        } else {
            view.chars.len()
        };
    }
    serialize(&view.chars)
}

pub fn selection_style(source: &str, start: usize, end: usize) -> Style {
    let view = parse(source);
    let start = start.min(view.chars.len());
    let end = end.min(view.chars.len()).max(start);
    if start == end {
        return Style::default();
    }
    let slice = &view.chars[start..end];
    let first = slice
        .iter()
        .find(|c| c.ch != '\n')
        .map(|c| c.style)
        .unwrap_or_default();
    Style {
        bold: slice.iter().filter(|c| c.ch != '\n').all(|c| c.style.bold),
        italic: slice.iter().filter(|c| c.ch != '\n').all(|c| c.style.italic),
        strike: slice.iter().filter(|c| c.ch != '\n').all(|c| c.style.strike),
        heading: if slice
            .iter()
            .filter(|c| c.ch != '\n')
            .all(|c| c.style.heading == first.heading)
        {
            first.heading
        } else {
            0
        },
        color: if slice
            .iter()
            .filter(|c| c.ch != '\n')
            .all(|c| c.style.color == first.color)
        {
            first.color
        } else {
            None
        },
        background: if slice
            .iter()
            .filter(|c| c.ch != '\n')
            .all(|c| c.style.background == first.background)
        {
            first.background
        } else {
            None
        },
        list: if slice
            .iter()
            .filter(|c| c.ch != '\n' && !c.style.list_marker)
            .all(|c| same_list_kind(c.style.list, first.list))
        {
            first.list
        } else {
            ListKind::None
        },
        list_marker: false,
    }
}

pub fn visible_to_source_char(source: &str, visible_cursor: usize) -> usize {
    let view = parse(source);
    if visible_cursor < view.chars.len() {
        view.chars[visible_cursor].src
    } else if let Some(last) = view.chars.last() {
        last.src + 1
    } else {
        0
    }
}

fn toggle_flag(
    source: &str,
    start: usize,
    end: usize,
    flag: fn(&mut Style) -> &mut bool,
) -> String {
    let view = parse(source);
    let start = start.min(view.chars.len());
    let end = end.min(view.chars.len()).max(start);
    if start == end {
        return source.to_string();
    }
    let turn_on = !view.chars[start..end]
        .iter()
        .filter(|c| c.ch != '\n')
        .all(|c| *flag(&mut c.style.clone()));
    map_range(source, start, end, |style| *flag(style) = turn_on)
}

fn map_range(source: &str, start: usize, end: usize, mut apply: impl FnMut(&mut Style)) -> String {
    let mut view = parse(source);
    let start = start.min(view.chars.len());
    let end = end.min(view.chars.len()).max(start);
    if start == end {
        return source.to_string();
    }
    for item in &mut view.chars[start..end] {
        if item.ch != '\n' {
            apply(&mut item.style);
        }
    }
    serialize(&view.chars)
}

fn toggle_list(source: &str, start: usize, end: usize, kind: ListKind) -> String {
    let view = parse(source);
    if view.chars.is_empty() {
        return source.to_string();
    }
    let start = start.min(view.chars.len());
    let end = end.min(view.chars.len()).max(start);
    if start == end {
        return source.to_string();
    }
    let mut lines: Vec<Vec<StyledChar>> = Vec::new();
    let mut line_start = 0;
    let mut covered = Vec::new();
    while line_start < view.chars.len() {
        let line_end = view.chars[line_start..]
            .iter()
            .position(|c| c.ch == '\n')
            .map(|rel| line_start + rel)
            .unwrap_or(view.chars.len());
        let overlaps = start < line_end.max(line_start + 1) && end > line_start;
        covered.push(overlaps);
        lines.push(view.chars[line_start..line_end].to_vec());
        if line_end < view.chars.len() {
            lines.last_mut().unwrap().push(view.chars[line_end].clone());
            line_start = line_end + 1;
        } else {
            break;
        }
    }
    let turn_off = covered.iter().enumerate().all(|(index, overlaps)| {
        !*overlaps
            || lines[index]
                .iter()
                .filter(|c| c.ch != '\n' && !c.style.list_marker)
                .all(|c| same_list_kind(c.style.list, kind))
                && lines[index]
                    .iter()
                    .any(|c| c.ch != '\n' && same_list_kind(c.style.list, kind))
    }) && covered.iter().any(|overlaps| *overlaps);
    let mut next = Vec::new();
    let mut number = 1u16;
    for (index, mut line) in lines.into_iter().enumerate() {
        let newline = line.last().is_some_and(|c| c.ch == '\n');
        if newline {
            line.pop();
        }
        if covered[index] {
            line.retain(|c| !c.style.list_marker);
            let target = if turn_off {
                ListKind::None
            } else if matches!(kind, ListKind::Number(_)) {
                let current = ListKind::Number(number);
                number = number.saturating_add(1);
                current
            } else {
                kind
            };
            for item in &mut line {
                item.style.list = target;
                item.style.list_marker = false;
                if target != ListKind::None {
                    item.style.heading = 0;
                }
            }
            if target != ListKind::None {
                let marker = list_marker_text(target);
                let mut prefix = Vec::new();
                for ch in marker.chars() {
                    prefix.push(StyledChar {
                        ch,
                        style: Style {
                            list: target,
                            list_marker: true,
                            ..Style::default()
                        },
                        src: 0,
                    });
                }
                prefix.append(&mut line);
                line = prefix;
            }
        }
        next.extend(line);
        if newline {
            next.push(StyledChar {
                ch: '\n',
                style: Style::default(),
                src: 0,
            });
        }
    }
    serialize(&next)
}

fn same_list_kind(a: ListKind, b: ListKind) -> bool {
    matches!(
        (a, b),
        (ListKind::None, ListKind::None)
            | (ListKind::Bullet, ListKind::Bullet)
            | (ListKind::Number(_), ListKind::Number(_))
            | (ListKind::Todo { .. }, ListKind::Todo { .. })
    )
}

fn list_marker_text(kind: ListKind) -> String {
    match kind {
        ListKind::Bullet => "• ".to_string(),
        ListKind::Number(n) => format!("{n}. "),
        ListKind::Todo { checked: true } => "☑ ".to_string(),
        ListKind::Todo { checked: false } => "☐ ".to_string(),
        ListKind::None => String::new(),
    }
}

fn list_prefix(chars: &[char], start: usize) -> Option<(ListKind, usize, String)> {
    if start > 0 && chars[start - 1] != '\n' {
        return None;
    }
    if chars.get(start) == Some(&'\\') {
        return None;
    }
    if let Some(todo) = todo_prefix(chars, start) {
        return Some(todo);
    }
    if chars.get(start) == Some(&'-') && chars.get(start + 1) == Some(&' ') {
        return Some((ListKind::Bullet, 2, "• ".to_string()));
    }
    if chars.get(start) == Some(&'*') && chars.get(start + 1) == Some(&' ') {
        return Some((ListKind::Bullet, 2, "• ".to_string()));
    }
    let mut digits = 0;
    while chars.get(start + digits).is_some_and(|ch| ch.is_ascii_digit()) {
        digits += 1;
    }
    if digits == 0 || chars.get(start + digits) != Some(&'.') || chars.get(start + digits + 1) != Some(&' ')
    {
        return None;
    }
    let number: String = chars[start..start + digits].iter().collect();
    let n = number.parse::<u16>().ok().filter(|n| *n > 0)?;
    Some((ListKind::Number(n), digits + 2, format!("{n}. ")))
}

fn todo_prefix(chars: &[char], start: usize) -> Option<(ListKind, usize, String)> {
    let bullet = chars.get(start) == Some(&'-') || chars.get(start) == Some(&'*');
    if !bullet
        || chars.get(start + 1) != Some(&' ')
        || chars.get(start + 2) != Some(&'[')
        || chars.get(start + 4) != Some(&']')
        || chars.get(start + 5) != Some(&' ')
    {
        return None;
    }
    let checked = match chars.get(start + 3) {
        Some(' ') => false,
        Some('x') | Some('X') => true,
        _ => return None,
    };
    Some((
        ListKind::Todo { checked },
        6,
        list_marker_text(ListKind::Todo { checked }),
    ))
}

fn looks_like_list_line(line: &[StyledChar]) -> bool {
    if line.first().is_some_and(|c| c.ch == '-' || c.ch == '*')
        && line.get(1).is_some_and(|c| c.ch == ' ')
    {
        return true;
    }
    let mut digits = 0;
    while line.get(digits).is_some_and(|c| c.ch.is_ascii_digit()) {
        digits += 1;
    }
    digits > 0 && line.get(digits).is_some_and(|c| c.ch == '.') && line.get(digits + 1).is_some_and(|c| c.ch == ' ')
}

fn heading_prefix(chars: &[char], start: usize) -> (u8, usize) {
    if start > 0 && chars[start - 1] != '\n' {
        return (0, 0);
    }
    if chars.get(start) == Some(&'\\') {
        return (0, 0);
    }
    let mut n = 0;
    while n < 6 && chars.get(start + n) == Some(&'#') {
        n += 1;
    }
    if n == 0 || chars.get(start + n) != Some(&' ') {
        return (0, 0);
    }
    (n as u8, n + 1)
}

fn parse_inline(
    chars: &[char],
    i: &mut usize,
    end: usize,
    style: &mut Style,
    out: &mut Vec<StyledChar>,
) {
    while *i < end {
        if chars[*i] == '\\' && *i + 1 < end {
            out.push(StyledChar {
                ch: chars[*i + 1],
                style: *style,
                src: *i + 1,
            });
            *i += 2;
            continue;
        }
        if let Some(next) = parse_span(chars, *i, end, style, out) {
            *i = next;
            continue;
        }
        if let Some(next) = parse_wrapped(chars, *i, end, style, out, "***", |s| {
            s.bold = true;
            s.italic = true;
        }) {
            *i = next;
            continue;
        }
        if let Some(next) = parse_wrapped(chars, *i, end, style, out, "**", |s| s.bold = true) {
            *i = next;
            continue;
        }
        if let Some(next) = parse_wrapped(chars, *i, end, style, out, "~~", |s| s.strike = true) {
            *i = next;
            continue;
        }
        if chars[*i] == '*' {
            if let Some(next) = parse_wrapped(chars, *i, end, style, out, "*", |s| s.italic = true) {
                *i = next;
                continue;
            }
        }
        out.push(StyledChar {
            ch: chars[*i],
            style: *style,
            src: *i,
        });
        *i += 1;
    }
}

fn parse_wrapped(
    chars: &[char],
    start: usize,
    end: usize,
    style: &Style,
    out: &mut Vec<StyledChar>,
    marker: &str,
    apply: impl Fn(&mut Style),
) -> Option<usize> {
    let marker: Vec<char> = marker.chars().collect();
    if !starts_with(chars, start, end, &marker) {
        return None;
    }
    let inner_start = start + marker.len();
    let close = find_marker(chars, inner_start, end, &marker)?;
    if close == inner_start {
        return None;
    }
    let mut inner = *style;
    apply(&mut inner);
    let mut i = inner_start;
    parse_inline(chars, &mut i, close, &mut inner, out);
    Some(close + marker.len())
}

fn parse_span(
    chars: &[char],
    start: usize,
    end: usize,
    style: &Style,
    out: &mut Vec<StyledChar>,
) -> Option<usize> {
    const PREFIX: &str = "<span style=\"";
    let prefix: Vec<char> = PREFIX.chars().collect();
    if !starts_with(chars, start, end, &prefix) {
        return None;
    }
    let mut inner = *style;
    let mut pos = start + prefix.len();
    let mut parsed_any = false;
    if let Some((rgb, next)) = parse_css_color(chars, pos, end, "color:#") {
        inner.color = Some(rgb);
        pos = next;
        parsed_any = true;
        if chars.get(pos) == Some(&';') {
            pos += 1;
        }
    }
    if let Some((rgb, next)) = parse_css_color(chars, pos, end, "background-color:#") {
        inner.background = Some(rgb);
        pos = next;
        parsed_any = true;
    }
    if !parsed_any || pos + 1 >= end || chars[pos] != '"' || chars[pos + 1] != '>' {
        return None;
    }
    let inner_start = pos + 2;
    let close_marker: Vec<char> = "</span>".chars().collect();
    let close = find_marker(chars, inner_start, end, &close_marker)?;
    let mut i = inner_start;
    parse_inline(chars, &mut i, close, &mut inner, out);
    Some(close + close_marker.len())
}

fn parse_css_color(
    chars: &[char],
    start: usize,
    end: usize,
    prefix: &str,
) -> Option<([u8; 3], usize)> {
    let marker: Vec<char> = prefix.chars().collect();
    if !starts_with(chars, start, end, &marker) {
        return None;
    }
    let hex_at = start + marker.len();
    if hex_at + 6 > end {
        return None;
    }
    let mut rgb = [0u8; 3];
    for (k, slot) in rgb.iter_mut().enumerate() {
        let hi = hex_val(chars[hex_at + k * 2])?;
        let lo = hex_val(chars[hex_at + k * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some((rgb, hex_at + 6))
}

fn serialize_inline(line: &[StyledChar], out: &mut String) {
    let mut i = 0;
    while i < line.len() {
        let style = line[i].style;
        let mut j = i + 1;
        while j < line.len() && same_inline(line[j].style, style) {
            j += 1;
        }
        let run = &line[i..j];
        match (style.color, style.background) {
            (Some(color), Some(background)) => out.push_str(&format!(
                "<span style=\"color:#{:02X}{:02X}{:02X};background-color:#{:02X}{:02X}{:02X}\">",
                color[0], color[1], color[2], background[0], background[1], background[2]
            )),
            (Some(color), None) => out.push_str(&format!(
                "<span style=\"color:#{:02X}{:02X}{:02X}\">",
                color[0], color[1], color[2]
            )),
            (None, Some(background)) => out.push_str(&format!(
                "<span style=\"background-color:#{:02X}{:02X}{:02X}\">",
                background[0], background[1], background[2]
            )),
            (None, None) => {}
        }
        if style.strike {
            out.push_str("~~");
        }
        if style.bold && style.italic {
            out.push_str("***");
        } else if style.bold {
            out.push_str("**");
        } else if style.italic {
            out.push('*');
        }
        for item in run {
            escape_char(item.ch, out);
        }
        if style.bold && style.italic {
            out.push_str("***");
        } else if style.bold {
            out.push_str("**");
        } else if style.italic {
            out.push('*');
        }
        if style.strike {
            out.push_str("~~");
        }
        if style.color.is_some() || style.background.is_some() {
            out.push_str("</span>");
        }
        i = j;
    }
}

fn same_inline(a: Style, b: Style) -> bool {
    a.bold == b.bold
        && a.italic == b.italic
        && a.strike == b.strike
        && a.color == b.color
        && a.background == b.background
}

fn escape_char(ch: char, out: &mut String) {
    if matches!(ch, '\\' | '*' | '~' | '<' | '`') {
        out.push('\\');
    }
    out.push(ch);
}

fn starts_with(chars: &[char], start: usize, end: usize, marker: &[char]) -> bool {
    start + marker.len() <= end && chars[start..start + marker.len()] == *marker
}

fn find_marker(chars: &[char], start: usize, end: usize, marker: &[char]) -> Option<usize> {
    let mut i = start;
    while i + marker.len() <= end {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i..i + marker.len()] == *marker {
            if marker == ['*'] {
                let prev_star = i > start && chars[i - 1] == '*';
                let next_star = i + 1 < end && chars[i + 1] == '*';
                if prev_star || next_star {
                    i += 1;
                    continue;
                }
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn hex_val(ch: char) -> Option<u8> {
    match ch {
        '0'..='9' => Some(ch as u8 - b'0'),
        'a'..='f' => Some(ch as u8 - b'a' + 10),
        'A'..='F' => Some(ch as u8 - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_markers_are_hidden_from_visible_text() {
        let view = parse("**粗体**");
        assert_eq!(view.visible, "粗体");
        assert!(view.chars.iter().all(|c| c.style.bold));
    }

    #[test]
    fn italic_strike_heading_and_color_are_parsed() {
        let italic = parse("*斜体*");
        assert_eq!(italic.visible, "斜体");
        assert!(italic.chars.iter().all(|c| c.style.italic));

        let strike = parse("~~删除~~");
        assert_eq!(strike.visible, "删除");
        assert!(strike.chars.iter().all(|c| c.style.strike));

        let heading = parse("## 标题");
        assert_eq!(heading.visible, "标题");
        assert!(heading.chars.iter().all(|c| c.style.heading == 2));

        let color = parse("<span style=\"color:#C24842\">红字</span>");
        assert_eq!(color.visible, "红字");
        assert!(color
            .chars
            .iter()
            .all(|c| c.style.color == Some([0xC2, 0x48, 0x42])));
    }

    #[test]
    fn unmatched_and_escaped_markers_stay_visible() {
        assert_eq!(visible_text("**未闭合"), "**未闭合");
        assert_eq!(visible_text(r"\*\*普通\*\*"), "**普通**");
        assert_eq!(visible_text(r"\# 不是标题"), "# 不是标题");
    }

    #[test]
    fn toggle_bold_wraps_and_unwraps_selection() {
        let wrapped = toggle_bold("你好世界", 0, 2);
        assert_eq!(visible_text(&wrapped), "你好世界");
        let view = parse(&wrapped);
        assert!(view.chars[0].style.bold && view.chars[1].style.bold);
        assert!(!view.chars[2].style.bold);

        let unwrapped = toggle_bold(&wrapped, 0, 2);
        assert_eq!(visible_text(&unwrapped), "你好世界");
        assert!(parse(&unwrapped).chars.iter().all(|c| !c.style.bold));
    }

    #[test]
    fn heading_applies_to_covered_lines_and_body_clears_it() {
        let headed = set_heading("一行\n二行", 0, 2, 1);
        let view = parse(&headed);
        assert_eq!(view.visible, "一行\n二行");
        assert_eq!(view.chars[0].style.heading, 1);
        assert_eq!(view.chars[3].style.heading, 0);

        let body = set_heading(&headed, 0, 2, 0);
        assert!(parse(&body).chars.iter().all(|c| c.style.heading == 0));
    }

    #[test]
    fn color_can_be_set_and_cleared() {
        let colored = set_color("文字", 0, 2, Some([0x11, 0x22, 0x33]));
        assert_eq!(
            parse(&colored).chars[0].style.color,
            Some([0x11, 0x22, 0x33])
        );
        let cleared = set_color(&colored, 0, 2, None);
        assert!(parse(&cleared).chars.iter().all(|c| c.style.color.is_none()));
    }

    #[test]
    fn background_can_be_set_cleared_and_kept_with_color() {
        let marked = set_background("文字", 0, 2, Some([0xF6, 0xE3, 0x8A]));
        let view = parse(&marked);
        assert_eq!(view.visible, "文字");
        assert_eq!(view.chars[0].style.background, Some([0xF6, 0xE3, 0x8A]));

        let colored = set_color(&marked, 0, 2, Some([0xC4, 0x47, 0x3A]));
        let both = parse(&colored);
        assert_eq!(both.chars[0].style.color, Some([0xC4, 0x47, 0x3A]));
        assert_eq!(both.chars[0].style.background, Some([0xF6, 0xE3, 0x8A]));

        let cleared = set_background(&colored, 0, 2, None);
        let after = parse(&cleared);
        assert!(after.chars.iter().all(|c| c.style.background.is_none()));
        assert_eq!(after.chars[0].style.color, Some([0xC4, 0x47, 0x3A]));
    }

    #[test]
    fn typing_inside_bold_keeps_bold() {
        let source = toggle_bold("你好", 0, 2);
        let edited = replace_visible(&source, "你X好");
        let view = parse(&edited);
        assert_eq!(view.visible, "你X好");
        assert!(view.chars.iter().all(|c| c.style.bold), "{edited}");
    }

    #[test]
    fn enter_in_heading_makes_the_new_line_body() {
        let source = set_heading("标题文字", 0, 2, 1);
        let edited = replace_visible(&source, "标题\n文字");
        let view = parse(&edited);
        assert_eq!(view.visible, "标题\n文字");
        assert_eq!(view.chars[0].style.heading, 1);
        assert_eq!(view.chars[3].style.heading, 0);
    }

    #[test]
    fn visible_cursor_maps_past_hidden_markers() {
        let source = "**ab**";
        assert_eq!(visible_to_source_char(source, 0), 2);
        assert_eq!(visible_to_source_char(source, 2), 4);
    }

    #[test]
    fn list_markers_are_hidden_and_shown_as_list_style() {
        let bullet = parse("- 一项");
        assert_eq!(bullet.visible, "• 一项");
        assert!(bullet.chars.iter().all(|c| c.style.list == ListKind::Bullet));

        let numbered = parse("1. 第一\n2. 第二");
        assert_eq!(numbered.visible, "1. 第一\n2. 第二");
        assert_eq!(numbered.chars[0].style.list, ListKind::Number(1));
        assert_eq!(numbered.chars[6].style.list, ListKind::Number(2));
    }

    #[test]
    fn toggle_lists_applies_to_covered_lines_and_can_clear() {
        let bullets = toggle_unordered("一行\n二行", 0, 5);
        assert_eq!(visible_text(&bullets), "• 一行\n• 二行");
        assert!(parse(&bullets)
            .chars
            .iter()
            .filter(|c| c.ch != '\n')
            .all(|c| c.style.list == ListKind::Bullet));

        let bullet_len = visible_text(&bullets).chars().count();
        let cleared = toggle_unordered(&bullets, 0, bullet_len);
        assert_eq!(visible_text(&cleared), "一行\n二行");
        assert!(parse(&cleared)
            .chars
            .iter()
            .all(|c| c.style.list == ListKind::None));

        let numbered = toggle_ordered("一行\n二行", 0, 5);
        assert_eq!(visible_text(&numbered), "1. 一行\n2. 二行");
        let numbered_len = visible_text(&numbered).chars().count();
        let back = toggle_ordered(&numbered, 0, numbered_len);
        assert_eq!(visible_text(&back), "一行\n二行");
    }

    #[test]
    fn switching_between_list_kinds_replaces_the_marker() {
        let bullets = toggle_unordered("一项", 0, 2);
        let numbered = toggle_ordered(&bullets, 0, 2);
        assert_eq!(visible_text(&numbered), "1. 一项");
        let bullets_again = toggle_unordered(&numbered, 0, 2);
        assert_eq!(visible_text(&bullets_again), "• 一项");
    }

    #[test]
    fn todo_markers_are_hidden_and_shown_as_checkboxes() {
        let open = parse("- [ ] 买菜");
        assert_eq!(open.visible, "☐ 买菜");
        assert!(open
            .chars
            .iter()
            .all(|c| c.style.list == ListKind::Todo { checked: false }));

        let done = parse("- [x] 买菜");
        assert_eq!(done.visible, "☑ 买菜");
        assert!(done
            .chars
            .iter()
            .all(|c| c.style.list == ListKind::Todo { checked: true }));
    }

    #[test]
    fn toggle_todo_applies_to_covered_lines_and_can_clear() {
        let todos = toggle_todo("一行\n二行", 0, 5);
        assert_eq!(visible_text(&todos), "☐ 一行\n☐ 二行");
        let todo_len = visible_text(&todos).chars().count();
        let cleared = toggle_todo(&todos, 0, todo_len);
        assert_eq!(visible_text(&cleared), "一行\n二行");
    }

    #[test]
    fn clicking_todo_marker_toggles_checked_state() {
        let source = toggle_todo("买菜", 0, 2);
        let checked = toggle_todo_check(&source, 0).expect("marker");
        assert_eq!(visible_text(&checked), "☑ 买菜");
        let open = toggle_todo_check(&checked, 0).expect("marker");
        assert_eq!(visible_text(&open), "☐ 买菜");
        assert!(toggle_todo_check(&open, 2).is_none());
    }

    #[test]
    fn backspace_after_todo_marker_removes_the_checkbox() {
        let source = "- [ ] 买菜";
        assert_eq!(visible_text(&replace_visible(source, "☐买菜")), "☐ 买菜");
        let cleared = backspace_todo_marker(source, 2).expect("marker");
        assert_eq!(visible_text(&cleared.0), "买菜");
        assert_eq!(cleared.1, 0);
        assert!(backspace_todo_marker(source, 3).is_none());
        let second = backspace_todo_marker("- [ ] 一行\n- [x] 二行", 7).expect("second");
        assert_eq!(visible_text(&second.0), "☐ 一行\n二行");
        assert_eq!(second.1, 5);
    }
}
