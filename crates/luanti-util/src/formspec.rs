// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Rust port of the upstream formspec STRING PARSER from
// src/gui/guiFormSpecMenu.cpp (parseElement dispatch, regenerateGui header
// scanning, and the element parsers it feeds).  Pure data level: this models
// the formspec document and its elements, *not* any GUI.  The retained-UI
// toolkit consumes this parser (see README).
//
// Modeling choice: positional/coordinate arguments are kept as their original
// raw strings so that to_formspec() reproduces the source bytes exactly
// (".5" must stay ".5", not become "0.5").  The upstream semantics that are
// observable at the data level are still exercised during parsing:
//   * stof/stoi prefix semantics (mystof/mystoi) validate numeric fields,
//   * precheckElement argument-count gates (with version > API leniency),
//   * bool-flag quirks (is_yes / "true" / "false" comparisons),
//   * container nesting with unclosed / unmatched diagnostics.
// Elements whose meaning is GUI-only or not yet modeled parse into
// FormspecElement::Unknown verbatim.

use crate::string::{is_number, is_yes, lowercase, mystoi, mystof, split, trim};
use crate::vector::V2f;

/// Upstream src/network/networkprotocol.cpp: const u16 FORMSPEC_API_VERSION = 12;
pub const FORMSPEC_API_VERSION: u16 = 12;

/// Escape character used by every upstream split() call in the parser.
const ESCAPE: char = '\\';

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum DiagnosticKind {
    /// errorstream in upstream (element dropped)
    Error,
    /// warningstream / infostream in upstream (element kept)
    Warning,
    /// info level ("Unknown DrawSpec: ...")
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormspecDiagnostic {
    pub kind: DiagnosticKind,
    pub message: String,
}

impl FormspecDiagnostic {
    fn error(message: impl Into<String>) -> Self {
        FormspecDiagnostic { kind: DiagnosticKind::Error, message: message.into() }
    }
    fn warning(message: impl Into<String>) -> Self {
        FormspecDiagnostic { kind: DiagnosticKind::Warning, message: message.into() }
    }
    fn info(message: impl Into<String>) -> Self {
        FormspecDiagnostic { kind: DiagnosticKind::Info, message: message.into() }
    }
}

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

/// `size[...]` / `invsize[...]` header element.  Coordinates are the raw
/// source strings; `x`/`y` are the parsed values (mystof, clamped to >= 0,
/// like upstream `MYMAX(0, stof(...))`).
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderSize {
    /// true if the element was the deprecated `invsize` (upstream logs a
    /// deprecation warning for it).
    pub invsize: bool,
    pub x: String,
    pub y: String,
    /// Parsed `MYMAX(0, stof(parts[0]))`.
    pub x_value: f32,
    /// Parsed `MYMAX(0, stof(parts[1]))` (part after a `;` is stripped, as
    /// upstream does for the `size[w,h;...]` legacy form).
    pub y_value: f32,
    /// Third comma-separated argument equal to `"true"` (locks the size to
    /// 800x600 upstream when `touch_gui` is off).
    pub lock_size: bool,
    /// Raw third argument if present.
    pub third: Option<String>,
    /// Whitespace that preceded `size`/`invsize` in the source.
    pub prefix: String,
}

/// One `position` / `anchor` / `padding` header element.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderVec2 {
    pub x: String,
    pub y: String,
    /// Parsed `stof` values.
    pub x_value: f32,
    pub y_value: f32,
    pub prefix: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StyleSelector {
    /// Raw selector text before any `:state` suffix, trimmed.
    pub selector: String,
    /// Bitmask of StyleSpec states (bit 0 focused, 1 hovered, 2 pressed;
    /// `default` maps to 0 like upstream STATE_DEFAULT).
    pub state_mask: u8,
    /// Raw `:state` suffix when present (for byte-exact reconstruction).
    pub state_raw: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StyleElement {
    pub style_type: bool,
    /// Selectors with their parsed state masks.
    pub selectors: Vec<StyleSelector>,
    /// (lowercased property name, raw trimmed value) in source order.
    pub properties: Vec<(String, String)>,
    /// Whitespace that preceded `style`/`style_type` in the source.
    pub prefix: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContainerElement {
    /// Offset arguments, raw (second argument is stripped after a `;` like
    /// upstream parseContainer).
    pub dx: String,
    pub dy: String,
    /// Parsed offsets (mystof).
    pub dx_value: f32,
    pub dy_value: f32,
    pub prefix: String,
}

/// A single positional+geometrical coordinate pair of raw strings plus the
/// parsed values.  Used by many elements.
#[derive(Debug, Clone, PartialEq)]
pub struct PosGeom {
    pub pos: (String, String),
    pub geom: (String, String),
    pub pos_value: (f32, f32),
    pub geom_value: (f32, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum FormspecElement {
    Container(ContainerElement),
    ContainerEnd { prefix: String },
    /// `list[location;listname;pos;geom;startindex]`
    List {
        posgeom: PosGeom,
        location: String,
        listname: String,
        /// Raw start index; empty string when absent.
        start: String,
        /// Parsed start index (mystoi), 0 when absent.
        start_value: i32,
        prefix: String,
    },
    /// `image[pos;geom;name;middle]` — 2-arg form has no geom/middle.
    Image {
        pos: (String, String),
        pos_value: (f32, f32),
        geom: Option<(String, String)>,
        geom_value: Option<(f32, f32)>,
        name: String,
        /// Raw middle rect argument if present.
        middle: Option<String>,
        prefix: String,
    },
    Button {
        /// `button`, `button_exit`, `button_url`, `button_url_exit` or
        /// `button_key` (the raw type name is preserved).
        type_name: String,
        posgeom: PosGeom,
        name: String,
        label: String,
        /// Only for the `_url` variants.
        url: Option<String>,
        prefix: String,
    },
    /// `field[name;label[;default]]` (simple form) or
    /// `field[pos;geom;name;label;default]` / `textarea[...]` (positioned
    /// form; both share upstream parseField).
    Field {
        type_name: String,
        /// `true` for the simple 3/4-arg form, `false` for the positioned
        /// 5-arg form.
        simple: bool,
        posgeom: Option<PosGeom>,
        name: String,
        label: String,
        /// The 3rd simple argument (default text); a 4th simple argument is
        /// accepted but ignored by upstream.
        default: String,
        prefix: String,
    },
    /// `pwdfield[pos;geom;name;label]` — exactly 4 arguments.
    PwdField {
        posgeom: PosGeom,
        name: String,
        label: String,
        prefix: String,
    },
    /// `dropdown[pos;geom;name;items;selected;index_event]`
    Dropdown {
        pos: (String, String),
        pos_value: (f32, f32),
        /// Raw geometry argument.  In real coordinates mode a single-number
        /// geometry gets an implicit `1` height (upstream quirk, reflected
        /// in `geom_value`).
        geom: String,
        geom_value: (f32, f32),
        name: String,
        items: String,
        selected: String,
        index_event: bool,
        prefix: String,
    },
    /// `tabheader[pos[;geom];name;buttons;index[;flags]]`
    TabHeader {
        pos: (String, String),
        pos_value: (f32, f32),
        /// Raw geometry when the 7-argument form is used.
        geom: Option<String>,
        /// Parsed geometry (with the upstream dummy-width quirk: a
        /// single-number geometry becomes width "1" + the number, i.e. only
        /// the height was given).
        geom_value: (f32, f32),
        auto_width: bool,
        name: String,
        buttons: String,
        index: String,
        index_value: i32,
        /// Raw flag strings when the optional flag arguments are present.
        show_background_raw: Option<String>,
        show_border_raw: Option<String>,
        /// Parsed flags (upstream: background off when arg == "true", border
        /// off when arg == "false"; anything else leaves the default on).
        show_background: bool,
        show_border: bool,
        prefix: String,
    },
    /// `item_image[pos;geom;item]`
    ItemImage { posgeom: PosGeom, item: String, prefix: String },
    /// `item_image_button[pos;geom;item;name;label]`
    ItemImageButton {
        posgeom: PosGeom,
        item: String,
        name: String,
        label: String,
        prefix: String,
    },
    /// `image_button` / `image_button_exit`
    ImageButton {
        exit: bool,
        posgeom: PosGeom,
        image: String,
        name: String,
        label: String,
        /// Raw noclip argument (parts[5]) when the 7+ form is used.
        noclip_raw: Option<String>,
        /// Raw border argument (parts[6]).
        border_raw: Option<String>,
        /// Raw pressed image argument (parts[7]).
        pressed_image: Option<String>,
        prefix: String,
    },
    /// `box[pos;geom;color]`
    Box { posgeom: PosGeom, color: String, prefix: String },
    /// `background[pos;geom;name;clip;middle]` / `background9[...]`
    Background {
        background9: bool,
        pos: (String, String),
        pos_value: (f32, f32),
        geom: (String, String),
        geom_value: (f32, f32),
        name: String,
        /// Raw clip argument; parsed with is_yes.
        clip_raw: Option<String>,
        clip: bool,
        middle: Option<String>,
        prefix: String,
    },
    /// `style[...]` / `style_type[...]`
    Style(StyleElement),
    /// `real_coordinates[value]` appearing in the body (header occurrences
    /// are folded into `FormspecDocument::real_coordinates`).
    RealCoordinates { value: String, value_is_yes: bool, prefix: String },
    /// Any element not modeled above, kept verbatim.
    Unknown { type_name: String, description: String, prefix: String },
}

impl FormspecElement {
    /// The raw type name (as trimmed from the source).
    pub fn type_name(&self) -> &str {
        match self {
            FormspecElement::Container(_) => "container",
            FormspecElement::ContainerEnd { .. } => "container_end",
            FormspecElement::List { .. } => "list",
            FormspecElement::Button { type_name, .. } => type_name,
            FormspecElement::Field { type_name, .. } => type_name,
            FormspecElement::PwdField { .. } => "pwdfield",
            FormspecElement::Dropdown { .. } => "dropdown",
            FormspecElement::TabHeader { .. } => "tabheader",
            FormspecElement::ItemImage { .. } => "item_image",
            FormspecElement::ItemImageButton { .. } => "item_image_button",
            FormspecElement::ImageButton { exit, .. } => {
                if *exit { "image_button_exit" } else { "image_button" }
            }
            FormspecElement::Box { .. } => "box",
            FormspecElement::Background { background9, .. } => {
                if *background9 { "background9" } else { "background" }
            }
            FormspecElement::Style(s) => {
                if s.style_type { "style_type" } else { "style" }
            }
            FormspecElement::RealCoordinates { .. } => "real_coordinates",
            FormspecElement::Image { .. } => "image",
            FormspecElement::Unknown { type_name, .. } => type_name,
        }
    }

    /// Whitespace that preceded the element type in the source.
    pub fn prefix(&self) -> &str {
        match self {
            FormspecElement::Container(c) => &c.prefix,
            FormspecElement::ContainerEnd { prefix } => prefix,
            FormspecElement::List { prefix, .. } => prefix,
            FormspecElement::Image { prefix, .. } => prefix,
            FormspecElement::Button { prefix, .. } => prefix,
            FormspecElement::Field { prefix, .. } => prefix,
            FormspecElement::PwdField { prefix, .. } => prefix,
            FormspecElement::Dropdown { prefix, .. } => prefix,
            FormspecElement::TabHeader { prefix, .. } => prefix,
            FormspecElement::ItemImage { prefix, .. } => prefix,
            FormspecElement::ItemImageButton { prefix, .. } => prefix,
            FormspecElement::ImageButton { prefix, .. } => prefix,
            FormspecElement::Box { prefix, .. } => prefix,
            FormspecElement::Background { prefix, .. } => prefix,
            FormspecElement::Style(s) => &s.prefix,
            FormspecElement::RealCoordinates { prefix, .. } => prefix,
            FormspecElement::Unknown { prefix, .. } => prefix,
        }
    }

    /// Reconstruct the `type[...]` source text (without the prefix and
    /// without the closing bracket; the caller adds `]`).
    pub fn to_source(&self) -> String {
        // A coordinate "x,y" is a single ';'-separated argument.
        fn xy(p: &(String, String)) -> String {
            format!("{},{}", p.0, p.1)
        }
        fn pg_args(pg: &PosGeom) -> [String; 2] {
            [xy(&pg.pos), xy(&pg.geom)]
        }
        let args: Vec<String> = match self {
            FormspecElement::Container(c) => {
                return format!("container[{},{}", c.dx, c.dy);
            }
            FormspecElement::ContainerEnd { .. } => vec![],
            FormspecElement::List { posgeom, location, listname, start, .. } => {
                let mut a = vec![location.clone(), listname.clone()];
                a.extend(pg_args(posgeom));
                if !start.is_empty() {
                    a.push(start.clone());
                }
                a
            }
            FormspecElement::Image { pos, geom, name, middle, .. } => {
                let mut a = vec![xy(pos)];
                if let Some((gw, gh)) = geom {
                    a.push(format!("{},{}", gw, gh));
                }
                a.push(name.clone());
                if let Some(m) = middle {
                    a.push(m.clone());
                }
                a
            }
            FormspecElement::Button { posgeom, name, label, url, type_name, .. } => {
                let mut a: Vec<String> = pg_args(posgeom).into();
                a.push(name.clone());
                a.push(label.clone());
                if type_name == "button_url" || type_name == "button_url_exit" {
                    a.push(url.clone().unwrap_or_default());
                }
                a
            }
            FormspecElement::Field { simple, posgeom, name, label, default, .. } => {
                if *simple {
                    vec![name.clone(), label.clone(), default.clone()]
                } else {
                    let pg = match posgeom {
                        Some(pg) => pg,
                        None => return String::new(),
                    };
                    let mut a: Vec<String> = pg_args(pg).into();
                    a.push(name.clone());
                    a.push(label.clone());
                    a.push(default.clone());
                    a
                }
            }
            FormspecElement::PwdField { posgeom, name, label, .. } => {
                let mut a: Vec<String> = pg_args(posgeom).into();
                a.push(name.clone());
                a.push(label.clone());
                a
            }
            FormspecElement::Dropdown { pos, geom, name, items, selected, index_event, .. } => {
                let mut a = vec![xy(pos), geom.clone(), name.clone(), items.clone(), selected.clone()];
                if *index_event {
                    a.push("true".to_string());
                }
                a
            }
            FormspecElement::TabHeader {
                pos, geom, name, buttons, index,
                show_background_raw, show_border_raw, ..
            } => {
                let mut a = vec![xy(pos)];
                if let Some(g) = geom {
                    a.push(g.clone());
                }
                a.push(name.clone());
                a.push(buttons.clone());
                a.push(index.clone());
                if show_background_raw.is_some() || show_border_raw.is_some() {
                    a.push(show_background_raw.clone().unwrap_or_default());
                    a.push(show_border_raw.clone().unwrap_or_default());
                }
                a
            }
            FormspecElement::ItemImage { posgeom, item, .. } => {
                let mut a: Vec<String> = pg_args(posgeom).into();
                a.push(item.clone());
                a
            }
            FormspecElement::ItemImageButton { posgeom, item, name, label, .. } => {
                let mut a: Vec<String> = pg_args(posgeom).into();
                a.push(item.clone());
                a.push(name.clone());
                a.push(label.clone());
                a
            }
            FormspecElement::ImageButton {
                posgeom, image, name, label, noclip_raw, border_raw,
                pressed_image, ..
            } => {
                let mut a: Vec<String> = pg_args(posgeom).into();
                a.push(image.clone());
                a.push(name.clone());
                a.push(label.clone());
                if noclip_raw.is_some() || border_raw.is_some() {
                    a.push(noclip_raw.clone().unwrap_or_default());
                    a.push(border_raw.clone().unwrap_or_default());
                }
                if let Some(p) = pressed_image {
                    a.push(p.clone());
                }
                a
            }
            FormspecElement::Box { posgeom, color, .. } => {
                let mut a: Vec<String> = pg_args(posgeom).into();
                a.push(color.clone());
                a
            }
            FormspecElement::Background { pos, geom, name, clip_raw, middle, .. } => {
                let mut a = vec![xy(pos), xy(geom), name.clone()];
                if let Some(c) = clip_raw {
                    a.push(c.clone());
                }
                if let Some(m) = middle {
                    a.push(m.clone());
                }
                a
            }
            FormspecElement::Style(s) => {
                let sel: Vec<String> = s
                    .selectors
                    .iter()
                    .map(|sel| match &sel.state_raw {
                        Some(state) => format!("{}:{}", sel.selector, state),
                        None => sel.selector.clone(),
                    })
                    .collect();
                let mut out = String::from(if s.style_type { "style_type[" } else { "style[" });
                out.push_str(&sel.join(","));
                for (k, v) in &s.properties {
                    out.push(';');
                    out.push_str(k);
                    out.push('=');
                    out.push_str(v);
                }
                return out;
            }
            FormspecElement::RealCoordinates { value, .. } => vec![value.clone()],
            FormspecElement::Unknown { type_name, description, .. } => {
                return format!("{}[{}", type_name, description);
            }
        };
        format!("{}[{}", self.type_name(), args.join(";"))
    }
}

// ---------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FormspecDocument {
    /// `formspec_version[N]` (mystoi).  Only read from element 1 (and any
    /// later version elements, which upstream parseElement also accepts).
    /// `None` when no version element was present (implicit version 1).
    pub version: Option<u32>,
    /// Whitespace prefix of the first header element (element 1).
    pub header_prefix: Option<String>,
    pub size: Option<HeaderSize>,
    pub position: Option<HeaderVec2>,
    pub anchor: Option<HeaderVec2>,
    pub padding: Option<HeaderVec2>,
    pub no_prepend: bool,
    /// Raw value inside `no_prepend[...]` when present in the header.
    pub no_prepend_raw: Option<String>,
    /// `real_coordinates` value; defaults to `version >= 2`.
    pub real_coordinates: bool,
    /// Raw value inside `real_coordinates[...]` when present in the header
    /// (`None` = defaulted from the version).
    pub real_coordinates_raw: Option<String>,
    pub real_coordinates_prefix: Option<String>,
    pub elements: Vec<FormspecElement>,
    pub diagnostics: Vec<FormspecDiagnostic>,
}

impl FormspecDocument {
    /// true if any parse diagnostic is an error (element dropped upstream).
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.kind == DiagnosticKind::Error)
    }
}

// ---------------------------------------------------------------------------
// Printer
// ---------------------------------------------------------------------------

/// Round-trip printer: reconstructs the formspec string from the document.
/// Byte-exact for well-formed input whose elements use canonical formatting
/// (the parser preserves raw argument strings and inter-element whitespace
/// prefixes; text after the final `]` that contains no `[` is dropped by the
/// upstream parser and therefore by this printer too).
pub fn to_formspec(doc: &FormspecDocument) -> String {
    let mut out = String::new();
    let mut header: Vec<(String, String)> = Vec::new(); // (prefix, text)
    if let Some(v) = doc.version {
        header.push((doc.header_prefix.clone().unwrap_or_default(), format!("formspec_version[{}", v)));
    }
    if let Some(s) = &doc.size {
        let mut h = String::from(if s.invsize { "invsize[" } else { "size[" });
        h.push_str(&s.x);
        h.push(',');
        h.push_str(&s.y);
        if let Some(t) = &s.third {
            h.push(',');
            h.push_str(t);
        }
        header.push((s.prefix.clone(), h));
    }
    for (name, v) in [
        ("position", &doc.position),
        ("anchor", &doc.anchor),
        ("padding", &doc.padding),
    ] {
        if let Some(v) = v {
            header.push((
                v.prefix.clone(),
                format!("{}[{},{}", name, v.x, v.y),
            ));
        }
    }
    if doc.no_prepend {
        header.push((
            String::new(),
            format!(
                "no_prepend[{}",
                doc.no_prepend_raw.as_deref().unwrap_or("true")
            ),
        ));
    }
    if let Some(raw) = &doc.real_coordinates_raw {
        header.push((
            doc.real_coordinates_prefix.clone().unwrap_or_default(),
            format!("real_coordinates[{}", raw),
        ));
    }
    for (prefix, text) in header {
        out.push_str(&prefix);
        out.push_str(&text);
        out.push(']');
    }
    for e in &doc.elements {
        out.push_str(e.prefix());
        out.push_str(&e.to_source());
        out.push(']');
    }
    out
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

/// Parse a formspec string (and optional prepend string) into a document.
///
/// Mirrors `GUIFormSpecMenu::regenerateGui`: the version is read from element
/// 1 only; then the header is scanned in the fixed order size/invsize ->
/// position -> anchor -> padding -> no_prepend -> real_coordinates (the
/// latter defaulting to `version >= 2`); remaining elements go through the
/// parseElement dispatch.  The prepend string is parsed with old
/// coordinates (real_coordinates = false) as upstream does.
pub fn parse_formspec(formspec: &str, prepend: &str) -> FormspecDocument {
    let mut doc = FormspecDocument::default();
    let mut p = Parser::new(&mut doc);
    p.run(formspec, prepend);
    doc
}

struct Parser<'a> {
    doc: &'a mut FormspecDocument,
    /// `data->type` equivalent: raw type of the element being parsed.
    type_name: String,
    version: u32,
    /// Whitespace prefix of the `formspec_version` element (element 1).
    version_prefix: String,
    real_coordinates: bool,
    /// Container offset stack (pos_offset in upstream).
    container_stack: Vec<V2f>,
    pos_offset: V2f,
    /// `property_warned` dedup set for unknown style properties.
    property_warned: std::collections::HashSet<String>,
}

impl<'a> Parser<'a> {
    fn new(doc: &'a mut FormspecDocument) -> Self {
        Parser {
            doc,
            type_name: String::new(),
            version: 1, // upstream: m_formspec_version = 1
            version_prefix: String::new(),
            real_coordinates: false,
            container_stack: Vec::new(),
            pos_offset: V2f::new(0.0, 0.0),
            property_warned: std::collections::HashSet::new(),
        }
    }

    fn diag(&mut self, d: FormspecDiagnostic) {
        self.doc.diagnostics.push(d);
    }

    fn run(&mut self, formspec: &str, prepend: &str) {
        let elements = split(formspec, ']', ESCAPE);
        let mut i = 0usize;

        // try to read version from first element only
        if let Some(first) = elements.first() {
            if self.parse_version_direct(first) {
                self.doc.header_prefix = Some(self.version_prefix.clone());
                i += 1;
            }
        }
        self.doc.version = if self.version > 1 || self.doc.header_prefix.is_some() {
            Some(self.version)
        } else {
            None
        };

        // we need size first in order to calculate image scale
        let mut explicit_size = false;
        while i < elements.len() {
            match self.parse_size_direct(&elements[i]) {
                Some(size) => {
                    explicit_size = true;
                    self.doc.size = Some(size);
                    i += 1;
                }
                None => break,
            }
        }
        let _ = explicit_size;

        // "position" element is always after "size" element if it used
        while i < elements.len() {
            match self.parse_vec2_direct(&elements[i], "position") {
                Some(v) => {
                    self.doc.position = Some(v);
                    i += 1;
                }
                None => break,
            }
        }
        while i < elements.len() {
            match self.parse_vec2_direct(&elements[i], "anchor") {
                Some(v) => {
                    self.doc.anchor = Some(v);
                    i += 1;
                }
                None => break,
            }
        }
        while i < elements.len() {
            match self.parse_vec2_direct(&elements[i], "padding") {
                Some(v) => {
                    self.doc.padding = Some(v);
                    i += 1;
                }
                None => break,
            }
        }

        // "no_prepend" element is always after "padding" and previous if used
        while i < elements.len() {
            if elements[i].is_empty() {
                break;
            }
            let parts = split(&elements[i], '[', ESCAPE);
            if trim(&parts[0]) == "no_prepend" {
                self.doc.no_prepend = true;
                self.doc.no_prepend_raw = Some(
                    parts.get(1).map(|s| trim(s).to_string()).unwrap_or_default(),
                );
                i += 1;
            } else {
                break;
            }
        }

        // real_coordinates: default version >= 2
        self.real_coordinates = self.version >= 2;
        while i < elements.len() {
            let parts = split(&elements[i], '[', ESCAPE);
            if trim(&parts[0]) != "real_coordinates" || parts.len() != 2 {
                break; // Invalid format
            }
            let val = trim(&parts[1]);
            self.real_coordinates = is_yes(val);
            self.doc.real_coordinates = self.real_coordinates;
            self.doc.real_coordinates_raw = Some(val.to_string());
            self.doc.real_coordinates_prefix = Some(prefix_of(&elements[i]));
            i += 1;
        }
        if self.doc.real_coordinates_raw.is_none() {
            self.doc.real_coordinates = self.real_coordinates;
        }

        // prepend elements: parsed with old coordinates (upstream backs up
        // and forces real_coordinates = false).
        if !prepend.is_empty() {
            let rc_backup = self.real_coordinates;
            let version_backup = self.version;
            self.real_coordinates = false;
            let prepend_elements = split(prepend, ']', ESCAPE);
            for element in &prepend_elements {
                self.parse_element(element);
            }
            self.version = version_backup;
            self.real_coordinates = rc_backup;
        }

        for element in &elements[i..] {
            self.parse_element(element);
        }

        if !self.container_stack.is_empty() {
            self.diag(FormspecDiagnostic::error(
                "Invalid formspec string: container was never closed!",
            ));
        }
    }

    /// Upstream parseVersionDirect.  Records the raw prefix for round trip.
    fn parse_version_direct(&mut self, data: &str) -> bool {
        if data.is_empty() {
            return false;
        }
        let parts = split(data, '[', ESCAPE);
        if parts.len() < 2 {
            return false;
        }
        if trim(&parts[0]) != "formspec_version" {
            return false;
        }
        if is_number(&parts[1]) {
            self.version = mystoi(&parts[1]) as u32;
            self.version_prefix = prefix_of(data);
            self.doc.version = Some(self.version);
            true
        } else {
            false
        }
    }

    fn parse_size_direct(&mut self, element: &str) -> Option<HeaderSize> {
        if element.is_empty() {
            return None;
        }
        let parts = split(element, '[', ESCAPE);
        if parts.len() < 2 {
            return None;
        }
        let type_name = trim(&parts[0]);
        if type_name != "size" && type_name != "invsize" {
            return None;
        }
        let invsize = type_name == "invsize";
        if invsize {
            self.diag(FormspecDiagnostic::warning(
                "Deprecated formspec element \"invsize\" is used",
            ));
        }
        self.parse_size(trim(&parts[1]), prefix_of(element), invsize)
    }

    /// Upstream parseSize (',' separated; no precheckElement due to ',').
    fn parse_size(&mut self, element: &str, prefix: String, invsize: bool) -> Option<HeaderSize> {
        let parts = split(element, ',', ESCAPE);
        let ok = parts.len() == 2
            || parts.len() == 3
            || (parts.len() > 3 && self.version > u32::from(FORMSPEC_API_VERSION));
        if ok {
            // Parsing strips the part after a ';' (legacy size[w,h;...]),
            // but the raw text is kept for byte-exact reconstruction.
            let y_stripped = match parts[1].find(';') {
                Some(pos) => parts[1][..pos].to_string(),
                None => parts[1].clone(),
            };
            let x_v = mystof(&parts[0]).max(0.0);
            let y_v = mystof(&y_stripped).max(0.0);
            let third = if parts.len() == 3 { Some(parts[2].clone()) } else { None };
            let lock_size = third.as_deref() == Some("true");
            return Some(HeaderSize {
                invsize,
                x: parts[0].clone(),
                y: parts[1].clone(),
                x_value: x_v,
                y_value: y_v,
                lock_size,
                third,
                prefix,
            });
        }
        self.diag(FormspecDiagnostic::error(format!(
            "Invalid size element ({}): '{}'",
            parts.len(),
            element
        )));
        None
    }

    /// Upstream parsePositionDirect / parseAnchorDirect / parsePaddingDirect
    /// (exactly two '['-parts) followed by parsePosition/parseAnchor/
    /// parsePadding (precheckElement 1,1).
    fn parse_vec2_direct(&mut self, element: &str, name: &str) -> Option<HeaderVec2> {
        if element.is_empty() {
            return None;
        }
        let parts = split(element, '[', ESCAPE);
        if parts.len() != 2 {
            return None;
        }
        if trim(&parts[0]) != name {
            return None;
        }
        let desc = trim(&parts[1]);
        let seps = split(desc, ';', ESCAPE);
        if seps.len() != 1 {
            self.diag(FormspecDiagnostic::error(format!(
                "Invalid {} element({}): '{}'",
                name,
                seps.len(),
                desc
            )));
            return None;
        }
        let v = split(desc, ',', ESCAPE);
        let x = v.first().cloned().unwrap_or_default();
        let y = v.get(1).cloned().unwrap_or_default();
        Some(HeaderVec2 {
            x_value: mystof(&x),
            y_value: mystof(&y),
            x,
            y,
            prefix: prefix_of(element),
        })
    }

    /// Upstream parseElement: the main dispatch.
    fn parse_element(&mut self, element: &str) {
        if element.is_empty() {
            return;
        }
        // Upstream parseElement retries parseVersionDirect on every element.
        if self.parse_version_direct(element) {
            return;
        }
        let pos = match element.find('[') {
            Some(p) => p,
            None => return,
        };
        let prefix = prefix_of(element);
        let type_name = trim(&element[..pos]).to_string();
        let description = element[pos + 1..].to_string();
        self.type_name = type_name.clone();

        match type_name.as_str() {
            "container" => self.parse_container(&description, prefix),
            "container_end" => self.parse_container_end(prefix),
            "list" => self.parse_list(&description, prefix),
            "image" => self.parse_image(&description, prefix),
            "button" | "button_exit" | "button_url" | "button_url_exit" | "button_key" => {
                self.parse_button(&description, prefix)
            }
            "field" | "textarea" => self.parse_field(&description, prefix),
            "pwdfield" => self.parse_pwdfield(&description, prefix),
            "dropdown" => self.parse_dropdown(&description, prefix),
            "tabheader" => self.parse_tabheader(&description, prefix),
            "item_image" => self.parse_item_image(&description, prefix),
            "item_image_button" => self.parse_item_image_button(&description, prefix),
            "image_button" | "image_button_exit" => self.parse_image_button(&description, prefix),
            "box" => self.parse_box(&description, prefix),
            "background" | "background9" => self.parse_background(&description, prefix),
            "style" | "style_type" => self.parse_style(&description, prefix),
            "real_coordinates" => {
                self.doc.elements.push(FormspecElement::RealCoordinates {
                    value_is_yes: is_yes(&description),
                    value: description,
                    prefix,
                });
            }
            _ => {
                self.diag(FormspecDiagnostic::info(format!(
                    "Unknown DrawSpec: type={}, data=\"{}\"",
                    type_name, description
                )));
                self.doc.elements.push(FormspecElement::Unknown {
                    type_name,
                    description,
                    prefix,
                });
            }
        }
    }

    /// Upstream precheckElement: splits on ';' (escape-aware, escapes kept)
    /// and enforces the argument-count gate, with leniency when the formspec
    /// version is newer than the API we know.
    fn precheck_element(&mut self, element: &str, args_min: usize, args_max: usize) -> Option<Vec<String>> {
        let parts = split(element, ';', ESCAPE);
        if parts.len() >= args_min
            && (parts.len() <= args_max || self.version > u32::from(FORMSPEC_API_VERSION))
        {
            return Some(parts);
        }
        self.diag(FormspecDiagnostic::error(format!(
            "Invalid {} element({}): '{}'",
            self.type_name,
            parts.len(),
            element
        )));
        None
    }

    fn parse_container(&mut self, element: &str, prefix: String) {
        let parts = split(element, ',', ESCAPE);
        if parts.len() >= 2 {
            let mut dy = parts[1].clone();
            if let Some(pos) = dy.find(';') {
                dy.truncate(pos);
            }
            let dx_v = mystof(&parts[0]);
            let dy_v = mystof(&dy);
            self.container_stack.push(self.pos_offset);
            self.pos_offset = V2f::new(self.pos_offset.x + dx_v, self.pos_offset.y + dy_v);
            self.doc.elements.push(FormspecElement::Container(ContainerElement {
                dx: parts[0].clone(),
                dy,
                dx_value: dx_v,
                dy_value: dy_v,
                prefix,
            }));
            return;
        }
        self.diag(FormspecDiagnostic::error(format!(
            "Invalid container start element ({}): '{}'",
            parts.len(),
            element
        )));
    }

    fn parse_container_end(&mut self, prefix: String) {
        let offset = match self.container_stack.pop() {
            Some(o) => o,
            None => {
                self.diag(FormspecDiagnostic::error(
                    "Invalid container end element, no matching container start element",
                ));
                return;
            }
        };
        self.pos_offset = offset;
        self.doc.elements.push(FormspecElement::ContainerEnd { prefix });
    }

    /// Helper: parse a "x,y" coordinate pair.
    fn parse_pos(&self, s: &str) -> ((String, String), (f32, f32)) {
        let v = split(s, ',', ESCAPE);
        let x = v.first().cloned().unwrap_or_default();
        let y = v.get(1).cloned().unwrap_or_default();
        ((x.clone(), y.clone()), (mystof(&x), mystof(&y)))
    }

    /// Helper: parse a "w,h" geometry pair (plain strings, validated later
    /// where upstream does stoi).
    fn parse_geom(&self, s: &str) -> ((String, String), (f32, f32)) {
        self.parse_pos(s)
    }

    fn make_posgeom(&self, pos_s: &str, geom_s: &str) -> PosGeom {
        let (pos, pv) = self.parse_pos(pos_s);
        let (geom, gv) = self.parse_geom(geom_s);
        PosGeom { pos, geom, pos_value: pv, geom_value: gv }
    }

    fn parse_list(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 4, 5) {
            Some(p) => p,
            None => return,
        };
        let location = parts[0].clone();
        let listname = parts[1].clone();
        let (pos, pv) = self.parse_pos(&parts[2]);
        let (geom, gv) = self.parse_geom(&parts[3]);
        let start = if parts.len() == 5 { parts[4].clone() } else { String::new() };
        let start_value = if start.is_empty() { 0 } else { mystoi(&start) };

        let gx = mystoi(&geom.0);
        let gy = mystoi(&geom.1);
        if gx <= 0 || gy <= 0 || start_value < 0 {
            self.diag(FormspecDiagnostic::error(format!(
                "Invalid list element: 'list[{}'",
                element
            )));
            return;
        }
        self.doc.elements.push(FormspecElement::List {
            posgeom: PosGeom { pos, geom, pos_value: pv, geom_value: gv },
            location,
            listname,
            start,
            start_value,
            prefix,
        });
    }

    /// Upstream parseMiddleRect validation (1, 2 or 4 comma-separated ints).
    fn validate_middle_rect(&mut self, value: &str) -> bool {
        let v = split(value, ',', ESCAPE);
        match v.len() {
            1 => {
                let _ = mystoi(&v[0]);
                true
            }
            2 => {
                let _ = mystoi(&v[0]);
                let _ = mystoi(&v[1]);
                true
            }
            4 => {
                for p in &v {
                    let _ = mystoi(p);
                }
                true
            }
            _ => {
                self.diag(FormspecDiagnostic::warning(format!(
                    "Invalid rectangle string format: \"{}\"",
                    value
                )));
                false
            }
        }
    }

    fn parse_image(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 2, 4) {
            Some(p) => p,
            None => return,
        };
        let (pos, pv) = self.parse_pos(&parts[0]);
        let geom_parts = if parts.len() >= 3 { Some(self.parse_geom(&parts[1])) } else { None };
        let name = parts[1 + (parts.len() >= 3) as usize].clone();
        let middle = if parts.len() >= 4 {
            if !self.validate_middle_rect(&parts[3]) {
                None
            } else {
                Some(parts[3].clone())
            }
        } else {
            None
        };
        self.doc.elements.push(FormspecElement::Image {
            pos_value: pv,
            geom_value: geom_parts.as_ref().map(|g| g.1),
            geom: geom_parts.map(|g| g.0),
            pos,
            name,
            middle,
            prefix,
        });
    }

    fn parse_button(&mut self, element: &str, prefix: String) {
        let have_url = self.type_name == "button_url" || self.type_name == "button_url_exit";
        let expected = if have_url { 5 } else { 4 };
        let parts = match self.precheck_element(element, expected, expected) {
            Some(p) => p,
            None => return,
        };
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        let name = parts[2].clone();
        let label = parts[3].clone();
        let url = if have_url { Some(parts[4].clone()) } else { None };
        self.doc.elements.push(FormspecElement::Button {
            type_name: self.type_name.clone(),
            posgeom,
            name,
            label,
            url,
            prefix,
        });
    }

    fn parse_field(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 3, 5) {
            Some(p) => p,
            None => return,
        };
        if parts.len() == 3 || parts.len() == 4 {
            self.doc.elements.push(FormspecElement::Field {
                type_name: self.type_name.clone(),
                simple: true,
                posgeom: None,
                name: parts[0].clone(),
                label: parts[1].clone(),
                default: parts[2].clone(),
                prefix,
            });
            return;
        }
        // positioned form (>= 5 arguments)
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        self.doc.elements.push(FormspecElement::Field {
            type_name: self.type_name.clone(),
            simple: false,
            posgeom: Some(posgeom),
            name: parts[2].clone(),
            label: parts[3].clone(),
            default: parts[4].clone(),
            prefix,
        });
    }

    fn parse_pwdfield(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 4, 4) {
            Some(p) => p,
            None => return,
        };
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        self.doc.elements.push(FormspecElement::PwdField {
            posgeom,
            name: parts[2].clone(),
            label: parts[3].clone(),
            prefix,
        });
    }

    fn parse_dropdown(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 5, 6) {
            Some(p) => p,
            None => return,
        };
        let (pos, pv) = self.parse_pos(&parts[0]);
        let name = parts[2].clone();
        let items = parts[3].clone();
        let selected = parts[4].clone();
        let index_event = parts.len() >= 6 && is_yes(&parts[5]);

        // real coordinates: single-number geometry gets an implicit height
        // of "1" (upstream quirk: v_geom.emplace_back("1")).
        let geom_raw = parts[1].clone();
        let gv = if self.real_coordinates {
            let v = split(&parts[1], ',', ESCAPE);
            if v.len() == 1 {
                (mystof(&v[0]), 1.0)
            } else {
                (mystof(&v[0]), mystof(v.get(1).map(|s| s.as_str()).unwrap_or("")))
            }
        } else {
            // legacy: width only, scaled by spacing.Y upstream
            (mystof(&parts[1]), 0.0)
        };
        self.doc.elements.push(FormspecElement::Dropdown {
            pos,
            pos_value: pv,
            geom: geom_raw,
            geom_value: gv,
            name,
            items,
            selected,
            index_event,
            prefix,
        });
    }

    fn parse_tabheader(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 4, 7) {
            Some(p) => p,
            None => return,
        };
        // Length 7: extra "height" parameter, only valid with real
        // coordinates.  5-part form is invalid.
        if parts.len() == 5 || (parts.len() == 7 && !self.real_coordinates) {
            self.diag(FormspecDiagnostic::error(format!(
                "Invalid tabheader element({}): 'tabheader[{}'",
                parts.len(),
                element
            )));
            return;
        }
        let (pos, pv) = self.parse_pos(&parts[0]);
        let mut i = 0usize;
        let mut auto_width = true;
        let mut geom_raw: Option<String> = None;
        let mut geom_value = (1.0, 1.0); // dummy width and height
        if parts.len() == 7 {
            i += 1;
            let v = split(&parts[1], ',', ESCAPE);
            if v.len() == 1 {
                // dummy value inserted at the beginning (upstream inserts
                // "1" as dummy width; only the height was given)
                geom_value = (1.0, mystof(&v[0]));
                geom_raw = Some(format!("1,{}", v[0]));
            } else {
                auto_width = false;
                geom_value = (mystof(&v[0]), mystof(v.get(1).map(|s| s.as_str()).unwrap_or("")));
                geom_raw = Some(parts[1].clone());
            }
        }
        let name = parts[i + 1].clone();
        let buttons = parts[i + 2].clone();
        let index = parts[i + 3].clone();
        let index_value = mystoi(&index) - 1;
        let mut show_background = true;
        let mut show_border = true;
        let mut show_background_raw = None;
        let mut show_border_raw = None;
        if parts.len() == 6 + i {
            // upstream quirks: background off only on literal "true",
            // border off only on literal "false"
            if parts[4 + i] == "true" {
                show_background = false;
            }
            if parts[5 + i] == "false" {
                show_border = false;
            }
            show_background_raw = Some(parts[4 + i].clone());
            show_border_raw = Some(parts[5 + i].clone());
        }
        self.doc.elements.push(FormspecElement::TabHeader {
            pos,
            pos_value: pv,
            geom: geom_raw,
            geom_value,
            auto_width,
            name,
            buttons,
            index,
            index_value,
            show_background_raw,
            show_border_raw,
            show_background,
            show_border,
            prefix,
        });
    }

    fn parse_item_image(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 3, 3) {
            Some(p) => p,
            None => return,
        };
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        self.doc.elements.push(FormspecElement::ItemImage {
            posgeom,
            item: parts[2].clone(),
            prefix,
        });
    }

    fn parse_item_image_button(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 5, 5) {
            Some(p) => p,
            None => return,
        };
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        self.doc.elements.push(FormspecElement::ItemImageButton {
            posgeom,
            item: parts[2].clone(),
            name: parts[3].clone(),
            label: parts[4].clone(),
            prefix,
        });
    }

    fn parse_image_button(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 5, 8) {
            Some(p) => p,
            None => return,
        };
        if parts.len() == 6 {
            // Invalid argument count (upstream special case).
            self.diag(FormspecDiagnostic::error(format!(
                "Invalid image_button element({}): 'image_button[{}'",
                parts.len(),
                element
            )));
            return;
        }
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        let image = parts[2].clone();
        let name = parts[3].clone();
        let label = parts[4].clone();
        let (noclip_raw, border_raw) = if parts.len() >= 7 {
            (Some(parts[5].clone()), Some(parts[6].clone()))
        } else {
            (None, None)
        };
        let pressed_image = if parts.len() >= 8 { Some(parts[7].clone()) } else { None };
        self.doc.elements.push(FormspecElement::ImageButton {
            exit: self.type_name == "image_button_exit",
            posgeom,
            image,
            name,
            label,
            noclip_raw,
            border_raw,
            pressed_image,
            prefix,
        });
    }

    fn parse_box(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 3, 3) {
            Some(p) => p,
            None => return,
        };
        let posgeom = self.make_posgeom(&parts[0], &parts[1]);
        self.doc.elements.push(FormspecElement::Box {
            posgeom,
            color: parts[2].clone(),
            prefix,
        });
    }

    fn parse_background(&mut self, element: &str, prefix: String) {
        let parts = match self.precheck_element(element, 3, 5) {
            Some(p) => p,
            None => return,
        };
        let (pos, pv) = self.parse_pos(&parts[0]);
        let (geom, gv) = self.parse_geom(&parts[1]);
        let name = parts[2].clone();
        let clip_raw = if parts.len() >= 4 { Some(parts[3].clone()) } else { None };
        let clip = parts.len() >= 4 && is_yes(&parts[3]);
        let middle = if parts.len() >= 5 {
            if !self.validate_middle_rect(&parts[4]) {
                None
            } else {
                Some(parts[4].clone())
            }
        } else {
            None
        };
        self.doc.elements.push(FormspecElement::Background {
            background9: self.type_name == "background9",
            pos,
            pos_value: pv,
            geom,
            geom_value: gv,
            name,
            clip_raw,
            clip,
            middle,
            prefix,
        });
    }

    /// Upstream parseStyle (style / style_type).
    fn parse_style(&mut self, element: &str, prefix: String) {
        let style_type = self.type_name == "style_type";
        let parts = split(element, ';', ESCAPE);
        if parts.len() < 2 {
            self.diag(FormspecDiagnostic::error(format!(
                "Invalid style element ({}): '{}'",
                parts.len(),
                element
            )));
            return;
        }

        // Parse properties
        let mut properties: Vec<(String, String)> = Vec::new();
        for part in &parts[1..] {
            let equal_pos = match part.find('=') {
                Some(p) => p,
                None => {
                    self.diag(FormspecDiagnostic::error(format!(
                        "Invalid style element (Property missing value): '{}'",
                        element
                    )));
                    continue;
                }
            };
            let propname = lowercase(trim(&part[..equal_pos]));
            let value = trim(&part[equal_pos + 1..]).to_string();
            if !STYLE_PROPERTIES.contains(&propname.as_str()) {
                // Upstream dedups this warning via property_warned.
                if !self.property_warned.contains(&propname) {
                    self.diag(FormspecDiagnostic::warning(format!(
                        "Invalid style element (Unknown property {}): '{}'",
                        propname, element
                    )));
                    self.property_warned.insert(propname);
                }
                continue;
            }
            properties.push((propname, value));
        }

        // Parse selectors with state masks
        let mut selectors: Vec<StyleSelector> = Vec::new();
        for raw_sel in split(&parts[0], ',', ESCAPE) {
            let mut selector = trim(&raw_sel).to_string();
            let mut state_valid = true;
            let mut state_mask: u8 = 0;
            let mut state_raw: Option<String> = None;
            if let Some(state_pos) = selector.find(':') {
                let state_str = selector[state_pos + 1..].to_string();
                selector.truncate(state_pos);
                if state_str.is_empty() {
                    self.diag(FormspecDiagnostic::error(format!(
                        "Invalid style element (Invalid state): '{}'",
                        element
                    )));
                    state_valid = false;
                } else {
                    for state in split(&state_str, '+', ESCAPE) {
                        match style_state_by_name(&state) {
                            Some(bit) => state_mask |= bit,
                            None => {
                                self.diag(FormspecDiagnostic::info(format!(
                                    "Unknown style state {} in element '{}'",
                                    state, element
                                )));
                                state_valid = false;
                                break;
                            }
                        }
                    }
                    if state_valid {
                        state_raw = Some(state_str);
                    }
                }
            }
            if !state_valid {
                continue; // skip this selector
            }
            selectors.push(StyleSelector { selector, state_mask, state_raw });
        }

        self.doc.elements.push(FormspecElement::Style(StyleElement {
            style_type,
            selectors,
            properties,
            prefix,
        }));
    }
}

/// Bit for a style state: default = 0 (no bit), focused = 1, hovered = 2,
/// pressed = 4 (matching upstream StyleSpec::State).
fn style_state_by_name(name: &str) -> Option<u8> {
    match name {
        "default" => Some(0),
        "focused" => Some(0b0001),
        "hovered" => Some(0b0010),
        "pressed" => Some(0b0100),
        _ => None,
    }
}

/// All StyleSpec property names accepted by upstream GetPropertyByName.
pub const STYLE_PROPERTIES: &[&str] = &[
    "textcolor",
    "bgcolor",
    "bgcolor_hovered",
    "bgcolor_pressed",
    "noclip",
    "border",
    "bgimg",
    "bgimg_hovered",
    "bgimg_middle",
    "bgimg_pressed",
    "fgimg",
    "fgimg_hovered",
    "fgimg_middle",
    "fgimg_pressed",
    "alpha",
    "content_offset",
    "padding",
    "font",
    "font_size",
    "halign",
    "valign",
    "colors",
    "bordercolors",
    "borderwidths",
    "sound",
    "spacing",
    "size",
    "editable",
];

/// Text before the first non-whitespace character of an element piece.
fn prefix_of(piece: &str) -> String {
    let idx = piece
        .find(|c: char| !c.is_whitespace())
        .unwrap_or(piece.len());
    piece[..idx].to_string()
}
