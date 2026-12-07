//! Adaptive Cards as a structured, flat list of rows (plan 8.8).
//!
//! [`crate::cards`] flattens a card into text for previews. This module keeps its structure so the
//! UI can draw it like Teams does: colored container bands ("AT RISK"), fact sets as two columns,
//! sized and colored text, column sets, images and action buttons. Slint cannot recurse, so the
//! card tree is flattened into [`Row`]s: a container becomes a band color on each of its rows, and
//! a column set becomes one row with a cell per column.
//!
//! Inputs (`Input.Text`, `Input.Number`, `Input.Date`, `Input.Time`, `Input.ChoiceSet`,
//! `Input.Toggle`) become input rows. `Action.Submit` and `Action.Execute` buttons carry their
//! action (`Button::action`); [`crate::card_invoke`] turns it into the bot invoke. `Action.OpenUrl`
//! opens the browser; the other actions are disabled buttons.
//!
//! Responsive cards (Linear's issue cards, for one) are drawn at the `standard` width: an element
//! whose `targetWidth` does not take it is left out (they come in a wide and a narrow copy), and a
//! container laid out by a `Layout.AreaGrid` that takes it becomes one column-set row per grid row.
//! A container's `selectAction` that opens a link makes its text a link to it. An image's `width`
//! or `height` in px sizes it in a column, and `themedUrls` gives its dark theme copy.

use base64::Engine;
use serde_json::Value;

/// `contentType` of the banner an announcement post carries in `properties.cards`.
pub const ANNOUNCEMENT_BANNER: &str = crate::delivery::ANNOUNCEMENT_CONTENT_TYPE;

/// The banner colors ironteams offers when it sends an announcement: name and `colorTheme` index.
pub const BANNER_THEMES: [(&str, u8); 5] = [
    ("blue", 0),
    ("green", 1),
    ("red", 2),
    ("yellow", 3),
    ("gray", 5),
];

/// How a banner `colorTheme` index (`"0"` to `"11"`) is drawn. The exact palette of Teams was not
/// captured, so this is an approximation by hue.
const THEME_BANDS: [Band; 12] = [
    Band::Accent,
    Band::Good,
    Band::Attention,
    Band::Warning,
    Band::Accent,
    Band::Emphasis,
    Band::Good,
    Band::Attention,
    Band::Warning,
    Band::Accent,
    Band::Emphasis,
    Band::Good,
];

/// Text color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Default,
    Dark,
    Light,
    Accent,
    Good,
    Warning,
    Attention,
}

/// Background of a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Band {
    #[default]
    None,
    Emphasis,
    Good,
    Attention,
    Warning,
    Accent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// `label` and `text` side by side.
    Fact,
    Columns,
    Image,
    Actions,
    /// The announcement banner: `text` is the headline, `band` the theme color.
    Banner,
    /// An input of the card: see [`Row::input`].
    Input,
}

/// What an input collects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// `Input.Text`, `Input.Number`, `Input.Date` and `Input.Time`: a line of text.
    Text,
    /// `Input.ChoiceSet`: one choice, or several when `multi`.
    Choice,
    /// `Input.Toggle`: one choice that is on (`value_on`) or off (`value_off`).
    Toggle,
}

/// One choice of a choice set; a toggle has one, titled like the toggle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub title: String,
    pub value: String,
}

/// An input of a card. Its value is a string: the text, the chosen values joined by commas, or
/// a toggle's on or off value, like Adaptive Cards submit them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub id: String,
    pub kind: InputKind,
    pub label: String,
    pub placeholder: String,
    /// The value the card starts with.
    pub value: String,
    pub multiline: bool,
    pub multi: bool,
    pub required: bool,
    pub choices: Vec<Choice>,
    /// A toggle's value when it is off (`valueOff`); its `choices[0].value` is the on value.
    pub value_off: String,
}

impl Input {
    /// Which choices are chosen when the input holds `current`.
    pub fn selected(&self, current: &str) -> Vec<bool> {
        match self.kind {
            InputKind::Text => Vec::new(),
            InputKind::Toggle => vec![self.choices.first().is_some_and(|c| c.value == current)],
            InputKind::Choice => {
                let held: Vec<&str> = current.split(',').map(str::trim).collect();
                self.choices
                    .iter()
                    .map(|c| held.contains(&c.value.as_str()))
                    .collect()
            }
        }
    }

    /// The value after choice `index` was picked while the input held `current`: a toggle flips,
    /// a multiple choice adds or drops the choice (in the order of the choices), a single choice
    /// takes it. An index out of range changes nothing.
    pub fn picked(&self, current: &str, index: usize) -> String {
        let Some(choice) = self.choices.get(index) else {
            return current.to_owned();
        };
        match self.kind {
            InputKind::Text => current.to_owned(),
            InputKind::Toggle => {
                if choice.value == current {
                    self.value_off.clone()
                } else {
                    choice.value.clone()
                }
            }
            InputKind::Choice if !self.multi => choice.value.clone(),
            InputKind::Choice => {
                let mut on = self.selected(current);
                on[index] = !on[index];
                self.choices
                    .iter()
                    .zip(on)
                    .filter(|(_, on)| *on)
                    .map(|(c, _)| c.value.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            }
        }
    }
}

/// One column of a column set.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// Markdown.
    pub text: String,
    /// Share of the row's width; `0.0` sizes the column to its text ("auto").
    pub stretch: f32,
    pub size: u8,
    pub bold: bool,
    pub tone: Tone,
    pub image: Option<String>,
    /// The image's copy for a dark theme (`themedUrls`), when it has one.
    pub image_dark: Option<String>,
    /// The image's size in px (`width` or `height`), `0` when the card gives none.
    pub image_px: u8,
}

/// An action button. `url` is `None` for actions ironteams cannot run; `action` holds the card's
/// `Action.Submit` or `Action.Execute`, which goes to the bot (see [`crate::card_invoke`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub title: String,
    pub url: Option<String>,
    pub action: Option<Value>,
}

/// One row of a drawn card.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: Kind,
    /// Markdown (`**bold**`, `_italic_`, `[text](url)`).
    pub text: String,
    pub label: String,
    /// Font size in px.
    pub size: u8,
    pub bold: bool,
    pub subtle: bool,
    pub tone: Tone,
    pub band: Band,
    pub cells: Vec<Cell>,
    pub buttons: Vec<Button>,
    pub image: String,
    /// The image's copy for a dark theme (`themedUrls`), or empty.
    pub image_dark: String,
    /// Set on an [`Kind::Input`] row.
    pub input: Option<Input>,
}

impl Row {
    fn new(kind: Kind, band: Band) -> Row {
        Row {
            kind,
            text: String::new(),
            label: String::new(),
            size: 14,
            bold: false,
            subtle: false,
            tone: Tone::Default,
            band,
            cells: Vec::new(),
            buttons: Vec::new(),
            image: String::new(),
            image_dark: String::new(),
            input: None,
        }
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn visible(v: &Value) -> bool {
    v.get("isVisible").and_then(Value::as_bool) != Some(false) && fits_width(s(v, "targetWidth"))
}

/// The width class a card is drawn at (`veryNarrow` 0, `narrow` 1, `standard` 2, `wide` 3).
const DRAWN_WIDTH: u8 = 2;

fn width_rank(name: &str) -> Option<u8> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "verynarrow" => 0,
        "narrow" => 1,
        "standard" => 2,
        "wide" => 3,
        _ => return None,
    })
}

/// Whether a `targetWidth` (`wide`, `atLeast:standard`, `atMost:narrow`, any case; empty: any
/// width) takes the width the card is drawn at. One that cannot be read takes it.
fn fits_width(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    if t.is_empty() {
        return true;
    }
    if let Some(w) = t.strip_prefix("atleast:") {
        width_rank(w).is_none_or(|r| DRAWN_WIDTH >= r)
    } else if let Some(w) = t.strip_prefix("atmost:") {
        width_rank(w).is_none_or(|r| DRAWN_WIDTH <= r)
    } else {
        width_rank(&t).is_none_or(|r| DRAWN_WIDTH == r)
    }
}

/// The URL of an image for a dark theme (`themedUrls`), when it has one.
fn dark_url(img: &Value) -> Option<String> {
    img.get("themedUrls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|t| s(t, "theme").eq_ignore_ascii_case("dark"))
        .map(|t| s(t, "url"))
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string)
}

/// An image's explicit size in px (`width`, else `height`, as `"16px"`), `0` when none.
fn image_px(img: &Value) -> u8 {
    ["width", "height"]
        .iter()
        .find_map(|k| {
            s(img, k)
                .strip_suffix("px")
                .and_then(|n| n.trim().parse::<f32>().ok())
        })
        .map_or(0, |n| n.clamp(1.0, 255.0) as u8)
}

/// The link a `selectAction` opens, when it opens one.
fn select_url(v: &Value) -> Option<String> {
    let a = v.get("selectAction")?;
    (s(a, "type") == "Action.OpenUrl")
        .then(|| s(a, "url"))
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string)
}

fn size_px(v: &Value) -> u8 {
    match s(v, "size").to_ascii_lowercase().as_str() {
        "small" => 12,
        "medium" => 16,
        "large" => 20,
        "extralarge" => 26,
        _ => 14,
    }
}

fn tone_of(v: &Value) -> Tone {
    match s(v, "color").to_ascii_lowercase().as_str() {
        "dark" => Tone::Dark,
        "light" => Tone::Light,
        "accent" => Tone::Accent,
        "good" => Tone::Good,
        "warning" => Tone::Warning,
        "attention" => Tone::Attention,
        _ => Tone::Default,
    }
}

fn band_of(style: &str) -> Option<Band> {
    Some(match style.to_ascii_lowercase().as_str() {
        "emphasis" => Band::Emphasis,
        // `positive` is not in the card schema, but Teams draws it (the Workflows templates use
        // it): the green of `good`.
        "good" | "positive" => Band::Good,
        "attention" => Band::Attention,
        "warning" => Band::Warning,
        "accent" => Band::Accent,
        "default" => Band::None,
        _ => return None,
    })
}

fn bold_of(v: &Value) -> bool {
    s(v, "weight").eq_ignore_ascii_case("bolder")
}

/// A text block marked `style: heading` is drawn bold, like Teams does.
fn heading_of(v: &Value) -> bool {
    s(v, "style").eq_ignore_ascii_case("heading")
}

fn text_row(v: &Value, band: Band) -> Row {
    let mut r = Row::new(Kind::Text, band);
    r.text = s(v, "text").to_string();
    r.size = size_px(v);
    r.bold = bold_of(v) || heading_of(v);
    r.subtle = v.get("isSubtle").and_then(Value::as_bool) == Some(true);
    r.tone = tone_of(v);
    r
}

fn rich_text(v: &Value) -> String {
    v.get("inlines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|i| {
            let t = i
                .as_str()
                .or_else(|| i.get("text").and_then(Value::as_str))
                .unwrap_or_default();
            let mut out = t.to_string();
            if bold_of(i) {
                out = format!("**{out}**");
            }
            if i.get("italic").and_then(Value::as_bool) == Some(true) {
                out = format!("_{out}_");
            }
            out
        })
        .collect()
}

fn button(a: &Value) -> Option<Button> {
    if !visible(a) {
        return None;
    }
    let title = s(a, "title");
    let title = if title.is_empty() { "Open" } else { title };
    let url = (s(a, "type") == "Action.OpenUrl")
        .then(|| s(a, "url"))
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string);
    let action = matches!(s(a, "type"), "Action.Submit" | "Action.Execute").then(|| a.clone());
    Some(Button {
        title: title.to_string(),
        url,
        action,
    })
}

fn actions_row(actions: &Value, band: Band) -> Option<Row> {
    let buttons: Vec<Button> = actions.as_array()?.iter().filter_map(button).collect();
    (!buttons.is_empty()).then(|| {
        let mut r = Row::new(Kind::Actions, band);
        r.buttons = buttons;
        r
    })
}

/// The text and first image of the items of a column.
fn cell_of(col: &Value) -> Cell {
    let mut texts: Vec<String> = Vec::new();
    let mut image: Option<&Value> = None;
    let (mut size, mut bold, mut tone) = (14, false, Tone::Default);
    fn collect<'a>(
        items: &'a Value,
        texts: &mut Vec<String>,
        image: &mut Option<&'a Value>,
        style: &mut (u8, bool, Tone),
    ) {
        for it in items
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| visible(i))
        {
            match s(it, "type") {
                "TextBlock" => {
                    if texts.is_empty() {
                        *style = (size_px(it), bold_of(it), tone_of(it));
                    }
                    texts.push(s(it, "text").to_string());
                }
                "RichTextBlock" => texts.push(rich_text(it)),
                "Image" => {
                    image.get_or_insert(it);
                }
                // A column set inside a column (an icon and its text): its columns' items.
                "ColumnSet" => {
                    for col in it
                        .get("columns")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter(|c| visible(c))
                    {
                        if let Some(inner) = col.get("items") {
                            collect(inner, texts, image, style);
                        }
                    }
                }
                "FactSet" => {
                    for f in it
                        .get("facts")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        texts.push(format!("**{}** {}", s(f, "title"), s(f, "value")));
                    }
                }
                _ => {
                    if let Some(inner) = it.get("items") {
                        collect(inner, texts, image, style);
                    }
                }
            }
        }
    }
    let mut style = (size, bold, tone);
    if let Some(items) = col.get("items") {
        collect(items, &mut texts, &mut image, &mut style);
    }
    (size, bold, tone) = style;
    let stretch = match col.get("width") {
        Some(Value::String(w)) if w.eq_ignore_ascii_case("auto") => 0.0,
        Some(Value::String(w)) if w.eq_ignore_ascii_case("stretch") => 1.0,
        Some(Value::String(w)) => w
            .trim_end_matches("px")
            .parse::<f32>()
            .map_or(1.0, |n| if w.ends_with("px") { 0.0 } else { n }),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(1.0) as f32,
        _ => 1.0,
    };
    Cell {
        text: texts.join("\n\n"),
        stretch,
        size,
        bold,
        tone,
        image: image.map(|i| s(i, "url").to_string()),
        image_dark: image.and_then(dark_url),
        image_px: image.map_or(0, image_px),
    }
}

/// The value of an input element: a string, or a number or bool written as text.
fn value_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// The row of an `Input.*` element; `None` for anything else or an input without an id.
fn input_row(v: &Value, band: Band) -> Option<Row> {
    let id = s(v, "id");
    if id.is_empty() {
        return None;
    }
    let kind = match s(v, "type") {
        "Input.Text" | "Input.Number" | "Input.Date" | "Input.Time" => InputKind::Text,
        "Input.ChoiceSet" => InputKind::Choice,
        "Input.Toggle" => InputKind::Toggle,
        _ => return None,
    };
    let mut input = Input {
        id: id.to_owned(),
        kind,
        label: s(v, "label").to_owned(),
        placeholder: s(v, "placeholder").to_owned(),
        value: value_text(v.get("value")),
        multiline: v.get("isMultiline").and_then(Value::as_bool) == Some(true),
        multi: v.get("isMultiSelect").and_then(Value::as_bool) == Some(true),
        required: v.get("isRequired").and_then(Value::as_bool) == Some(true),
        choices: Vec::new(),
        value_off: String::new(),
    };
    match kind {
        InputKind::Text => {}
        InputKind::Choice => {
            input.choices = v
                .get("choices")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|c| Choice {
                    title: s(c, "title").to_owned(),
                    value: value_text(c.get("value")),
                })
                .collect();
        }
        InputKind::Toggle => {
            let on = Some(s(v, "valueOn"))
                .filter(|t| !t.is_empty())
                .unwrap_or("true");
            input.choices = vec![Choice {
                title: s(v, "title").to_owned(),
                value: on.to_owned(),
            }];
            input.value_off = Some(s(v, "valueOff"))
                .filter(|t| !t.is_empty())
                .unwrap_or("false")
                .to_owned();
            if input.value.is_empty() {
                input.value = input.value_off.clone();
            }
        }
    }
    let mut r = Row::new(Kind::Input, band);
    r.label = input.label.clone();
    r.input = Some(input);
    Some(r)
}

fn walk(items: &Value, band: Band, out: &mut Vec<Row>) {
    for it in items
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| visible(i))
    {
        match s(it, "type") {
            "TextBlock" => out.push(text_row(it, band)),
            "RichTextBlock" => {
                let mut r = text_row(it, band);
                r.text = rich_text(it);
                out.push(r);
            }
            "FactSet" => {
                for f in it
                    .get("facts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let mut r = Row::new(Kind::Fact, band);
                    r.label = s(f, "title").to_string();
                    r.text = s(f, "value").to_string();
                    out.push(r);
                }
            }
            "Image" => {
                let url = s(it, "url");
                if url.starts_with("https://") || url.starts_with("http://") {
                    let mut r = Row::new(Kind::Image, band);
                    r.image = url.to_string();
                    r.image_dark = dark_url(it).unwrap_or_default();
                    r.text = s(it, "altText").to_string();
                    out.push(r);
                }
            }
            "ColumnSet" => {
                let cols: Vec<&Value> = it
                    .get("columns")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|c| visible(c))
                    .collect();
                // A column set can carry its own style as well.
                let own = band_of(s(it, "style")).unwrap_or(band);
                let mut r = Row::new(Kind::Columns, own);
                r.cells = cols.iter().map(|c| cell_of(c)).collect();
                if !r.cells.is_empty() {
                    out.push(r);
                }
            }
            "Container" => {
                let inner = band_of(s(it, "style")).unwrap_or(band);
                let first = out.len();
                if let Some(grid) = area_grid(it) {
                    grid_rows(it, grid, inner, out);
                } else if let Some(items) = it.get("items") {
                    walk(items, inner, out);
                }
                // A container that opens a link when clicked: its text is that link.
                if let Some(url) = select_url(it) {
                    for r in &mut out[first..] {
                        if r.kind == Kind::Text && !r.text.is_empty() && !r.text.contains('[') {
                            r.text = format!("[{}]({url})", r.text.replace(']', ""));
                        }
                    }
                }
            }
            "ActionSet" => {
                if let Some(r) = it.get("actions").and_then(|a| actions_row(a, band)) {
                    out.push(r);
                }
            }
            t if t.starts_with("Input.") => out.extend(input_row(it, band)),
            _ => {}
        }
    }
}

/// The first `Layout.AreaGrid` of a container's `layouts` that takes the drawn width.
fn area_grid(container: &Value) -> Option<&Value> {
    container
        .get("layouts")
        .and_then(Value::as_array)?
        .iter()
        .filter(|l| fits_width(s(l, "targetWidth")))
        .find(|l| s(l, "type") == "Layout.AreaGrid")
}

/// A container laid out by an area grid: one column-set row per grid row, each item a cell in its
/// area's column (in column order); items in no known area follow as they are.
fn grid_rows(container: &Value, grid: &Value, band: Band, out: &mut Vec<Row>) {
    let widths: Vec<Value> = grid
        .get("columns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // name -> (row, column), both from 1.
    let place = |name: &str| -> Option<(u64, u64)> {
        grid.get("areas")
            .and_then(Value::as_array)?
            .iter()
            .find(|a| s(a, "name") == name)
            .map(|a| {
                let n = |k: &str| a.get(k).and_then(Value::as_u64).unwrap_or(1).max(1);
                (n("row"), n("column"))
            })
    };
    let mut placed: Vec<(u64, u64, &Value)> = Vec::new();
    let mut rest: Vec<Value> = Vec::new();
    for it in container
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|i| visible(i))
    {
        match place(s(it, "grid.area")) {
            Some((row, col)) => placed.push((row, col, it)),
            None => rest.push(it.clone()),
        }
    }
    placed.sort_by_key(|(row, col, _)| (*row, *col));
    let mut rows: Vec<u64> = placed.iter().map(|(row, _, _)| *row).collect();
    rows.dedup();
    for row in rows {
        let cells: Vec<Cell> = placed
            .iter()
            .filter(|(r, _, _)| *r == row)
            .map(|(_, col, it)| {
                let width = widths
                    .get((*col - 1) as usize)
                    .cloned()
                    .unwrap_or_else(|| Value::String("stretch".into()));
                cell_of(&serde_json::json!({"items": [it], "width": width}))
            })
            .collect();
        if !cells.is_empty() {
            let mut r = Row::new(Kind::Columns, band);
            r.cells = cells;
            out.push(r);
        }
    }
    if !rest.is_empty() {
        walk(&Value::Array(rest), band, out);
    }
}

fn adaptive_rows(card: &Value) -> Vec<Row> {
    let mut out = Vec::new();
    if let Some(body) = card.get("body") {
        walk(body, Band::None, &mut out);
    }
    if let Some(r) = card.get("actions").and_then(|a| actions_row(a, Band::None)) {
        out.push(r);
    }
    out
}

fn hero_rows(card: &Value) -> Vec<Row> {
    let mut out = Vec::new();
    for (key, bold) in [("title", true), ("subtitle", false), ("text", false)] {
        let t = s(card, key);
        if !t.is_empty() {
            let mut r = Row::new(Kind::Text, Band::None);
            r.text = t.to_string();
            r.bold = bold;
            out.push(r);
        }
    }
    let buttons: Vec<Button> = card
        .get("buttons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|b| Button {
            title: s(b, "title").to_string(),
            url: Some(s(b, "value").to_string())
                .filter(|u| u.starts_with("https://") || u.starts_with("http://")),
            action: None,
        })
        .collect();
    if !buttons.is_empty() {
        let mut r = Row::new(Kind::Actions, Band::None);
        r.buttons = buttons;
        out.push(r);
    }
    out
}

fn banner_row(content: &Value, headline: &str) -> Row {
    let theme = content
        .pointer("/imageData/colorTheme")
        .or_else(|| content.get("colorTheme"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let band = match theme.to_ascii_lowercase().as_str() {
        "green" | "good" => Band::Good,
        "red" | "attention" => Band::Attention,
        "yellow" | "orange" | "warning" => Band::Warning,
        "blue" | "accent" | "purple" => Band::Accent,
        n => n
            .parse::<usize>()
            .ok()
            .and_then(|i| THEME_BANDS.get(i).copied())
            .unwrap_or(Band::Emphasis),
    };
    let mut r = Row::new(Kind::Banner, band);
    r.text = headline.to_string();
    r.size = 20;
    r.bold = true;
    r
}

/// The `content` of an attachment: an object, or a JSON string of one.
fn content_of(a: &Value) -> Value {
    match a.get("content") {
        Some(Value::String(t)) => serde_json::from_str(t).unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    }
}

/// Rows for a list of attachments (`[{contentType, content}]`). Voice and video cards and
/// anything unknown give no rows: the caller shows the flattened text for those.
/// `headline` is the post's `properties.title`, shown on an announcement banner.
pub fn rows_for_attachments(attachments: &Value, headline: &str) -> Vec<Row> {
    let mut out = Vec::new();
    for a in attachments.as_array().into_iter().flatten() {
        let ct = s(a, "contentType");
        let content = content_of(a);
        if ct == ANNOUNCEMENT_BANNER {
            out.insert(0, banner_row(&content, headline));
        } else if ct.ends_with(".card.adaptive") || ct == "application/vnd.microsoft.card.adaptive"
        {
            out.extend(adaptive_rows(&content));
        } else if ct.ends_with(".card.hero") || ct.ends_with(".card.thumbnail") {
            out.extend(hero_rows(&content));
        }
    }
    out
}

/// The attachments of a `RichText/Media_Card` message: the base64 card in `<Swift b64="…">`.
pub fn swift_attachments(content: &str) -> Option<Value> {
    let start = content.find("b64=\"")? + 5;
    let end = start + content[start..].find('"')?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(content[start..end].trim())
        .ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    Some(v.get("attachments").cloned().unwrap_or(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn adaptive(card: Value) -> Value {
        json!([{"contentType": "application/vnd.microsoft.card.adaptive", "content": card}])
    }

    /// A Workflows-style "release readiness" card: a colored band, a fact set, columns and links.
    fn release_card() -> Value {
        json!({
            "type": "AdaptiveCard",
            "body": [
                {"type": "Container", "style": "attention", "items": [
                    {"type": "TextBlock", "text": "AT RISK", "weight": "Bolder", "color": "Light"},
                    {"type": "TextBlock", "text": "Release readiness", "size": "Large", "weight": "Bolder"}
                ]},
                {"type": "FactSet", "facts": [
                    {"title": "Owner", "value": "ironteams"},
                    {"title": "Date", "value": "Friday"}
                ]},
                {"type": "ColumnSet", "columns": [
                    {"type": "Column", "width": "auto", "items": [{"type": "Image", "url": "https://example.com/i.png"}]},
                    {"type": "Column", "width": "stretch", "items": [
                        {"type": "TextBlock", "text": "**3** open items", "size": "Medium", "color": "Warning"}
                    ]}
                ]},
                {"type": "TextBlock", "text": "hidden", "isVisible": false},
                {"type": "ActionSet", "actions": [
                    {"type": "Action.OpenUrl", "title": "Open run", "url": "https://example.com/run/1"},
                    {"type": "Action.Submit", "title": "Approve"}
                ]}
            ],
            "actions": [{"type": "Action.OpenUrl", "title": "Docs", "url": "javascript:alert(1)"}]
        })
    }

    #[test]
    fn container_style_becomes_a_band_on_each_row() {
        let rows = rows_for_attachments(&adaptive(release_card()), "");
        assert_eq!(rows[0].text, "AT RISK");
        assert_eq!(rows[0].band, Band::Attention);
        assert_eq!(rows[0].tone, Tone::Light);
        assert!(rows[0].bold);
        assert_eq!(
            rows[1].band,
            Band::Attention,
            "the whole container is banded"
        );
        assert_eq!(rows[1].size, 20, "size large is 20 px");
        assert_eq!(rows[2].band, Band::None, "rows after the container are not");
    }

    #[test]
    fn a_positive_container_is_green_and_a_heading_is_bold() {
        let card = serde_json::json!({
            "type": "AdaptiveCard", "version": "1.2",
            "body": [
                {"type": "Container", "style": "positive", "items": [
                    {"type": "TextBlock", "text": "Deployed"}]},
                {"type": "TextBlock", "text": "Details", "style": "heading"},
                {"type": "TextBlock", "text": "plain"}
            ]
        });
        let rows = rows_for_attachments(&adaptive(card), "");
        assert_eq!(rows[0].band, Band::Good, "positive is drawn like good");
        assert_eq!(rows[1].band, Band::None);
        assert!(rows[1].bold, "a heading is bold");
        assert!(!rows[2].bold);
    }

    #[test]
    fn fact_sets_are_two_column_rows() {
        let rows = rows_for_attachments(&adaptive(release_card()), "");
        let facts: Vec<_> = rows.iter().filter(|r| r.kind == Kind::Fact).collect();
        assert_eq!(facts.len(), 2);
        assert_eq!(
            (facts[0].label.as_str(), facts[0].text.as_str()),
            ("Owner", "ironteams")
        );
    }

    #[test]
    fn column_sets_keep_widths_text_and_images() {
        let rows = rows_for_attachments(&adaptive(release_card()), "");
        let cols = rows.iter().find(|r| r.kind == Kind::Columns).unwrap();
        assert_eq!(cols.cells.len(), 2);
        assert_eq!(cols.cells[0].stretch, 0.0, "auto width");
        assert_eq!(
            cols.cells[0].image.as_deref(),
            Some("https://example.com/i.png")
        );
        assert_eq!(cols.cells[1].stretch, 1.0);
        assert_eq!(cols.cells[1].text, "**3** open items");
        assert_eq!(cols.cells[1].size, 16);
        assert_eq!(cols.cells[1].tone, Tone::Warning);
    }

    #[test]
    fn open_url_buttons_work_and_the_rest_are_disabled() {
        let rows = rows_for_attachments(&adaptive(release_card()), "");
        let sets: Vec<_> = rows.iter().filter(|r| r.kind == Kind::Actions).collect();
        assert_eq!(sets.len(), 2, "the ActionSet and the card's own actions");
        assert_eq!(
            sets[0].buttons[0].url.as_deref(),
            Some("https://example.com/run/1")
        );
        assert_eq!(sets[0].buttons[1].url, None, "Action.Submit has no link");
        assert_eq!(sets[0].buttons[0].action, None, "a link is not an invoke");
        assert_eq!(
            sets[0].buttons[1]
                .action
                .as_ref()
                .map(|a| a["type"].as_str()),
            Some(Some("Action.Submit")),
            "the action goes to the bot"
        );
        assert_eq!(
            sets[1].buttons[0].url, None,
            "a javascript: url never opens"
        );
        assert!(rows.iter().all(|r| r.text != "hidden"));
    }

    #[test]
    fn hero_cards_and_unknown_cards() {
        let a = json!([{"contentType": "application/vnd.microsoft.card.hero",
            "content": "{\"title\":\"Hi\",\"text\":\"There\",\"buttons\":[{\"title\":\"Go\",\"value\":\"https://x.com\"}]}"}]);
        let rows = rows_for_attachments(&a, "");
        assert_eq!(rows.len(), 3);
        assert!(rows[0].bold);
        assert_eq!(rows[2].buttons[0].url.as_deref(), Some("https://x.com"));
        let audio = json!([{"contentType": "application/vnd.microsoft.card.audio", "content": {}}]);
        assert!(rows_for_attachments(&audio, "").is_empty());
    }

    #[test]
    fn announcement_banner_goes_first_with_the_headline() {
        let a = json!([
            {"contentType": "application/vnd.microsoft.card.adaptive", "content": {"body": [{"type": "TextBlock", "text": "body"}]}},
            {"contentType": ANNOUNCEMENT_BANNER, "content": {"imageData": {"colorTheme": "green"}}}
        ]);
        let rows = rows_for_attachments(&a, "Big news");
        assert_eq!(rows[0].kind, Kind::Banner);
        assert_eq!(rows[0].text, "Big news");
        assert_eq!(rows[0].band, Band::Good);
        assert_eq!(rows[1].text, "body");
    }

    #[test]
    fn banner_themes_are_indexes_and_each_offered_color_draws_in_its_own_band() {
        let band_of = |theme: &str| {
            let a = json!([{"contentType": ANNOUNCEMENT_BANNER, "content": {"colorTheme": theme}}]);
            rows_for_attachments(&a, "H")[0].band
        };
        assert_eq!(band_of("1"), Band::Good);
        assert_eq!(band_of("2"), Band::Attention);
        assert_eq!(band_of("99"), Band::Emphasis, "outside the palette");
        let offered: Vec<Band> = BANNER_THEMES
            .iter()
            .map(|(_, i)| band_of(&i.to_string()))
            .collect();
        assert_eq!(
            offered,
            [
                Band::Accent,
                Band::Good,
                Band::Attention,
                Band::Warning,
                Band::Emphasis
            ]
        );
    }

    #[test]
    fn swift_content_decodes_to_attachments() {
        let payload = json!({"attachments": adaptive(json!({"body": [{"type": "TextBlock", "text": "hi"}]}))});
        let b64 = base64::engine::general_purpose::STANDARD.encode(payload.to_string());
        let content =
            format!("<URIObject type=\"SWIFT.1\"><Swift b64=\"{b64}\"></Swift></URIObject>");
        let att = swift_attachments(&content).unwrap();
        assert_eq!(rows_for_attachments(&att, "")[0].text, "hi");
        assert!(swift_attachments("<Swift b64=\"!!!\">").is_none());
    }

    /// A poll card as a Forms-style bot sends it: a question, a choice set and a vote button.
    fn poll_card() -> Value {
        json!({
            "type": "AdaptiveCard",
            "body": [
                {"type": "TextBlock", "text": "Lunch?", "weight": "Bolder"},
                {"type": "Input.ChoiceSet", "id": "choice", "isMultiSelect": true,
                 "isRequired": true, "label": "Pick", "value": "b",
                 "choices": [
                    {"title": "Pizza", "value": "a"},
                    {"title": "Falafel", "value": "b"},
                    {"title": "Salad", "value": "c"}]},
                {"type": "Input.Text", "id": "why", "placeholder": "Why?", "isMultiline": true},
                {"type": "Input.Toggle", "id": "anon", "title": "Anonymous", "valueOn": "yes"},
                {"type": "Input.Text", "text": "no id, no input"}
            ],
            "actions": [
                {"type": "Action.Execute", "title": "Vote", "verb": "vote", "data": {"poll": "p1"}}
            ]
        })
    }

    #[test]
    fn inputs_become_rows_in_card_order_and_the_vote_button_keeps_its_action() {
        let rows = rows_for_attachments(&adaptive(poll_card()), "");
        let kinds: Vec<Kind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Text,
                Kind::Input,
                Kind::Input,
                Kind::Input,
                Kind::Actions
            ]
        );
        let choice = rows[1].input.as_ref().unwrap();
        assert_eq!(choice.id, "choice");
        assert_eq!(choice.kind, InputKind::Choice);
        assert!(choice.multi && choice.required);
        assert_eq!(choice.label, "Pick");
        let titles: Vec<&str> = choice.choices.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Pizza", "Falafel", "Salad"]);
        let text = rows[2].input.as_ref().unwrap();
        assert_eq!((text.kind, text.multiline), (InputKind::Text, true));
        assert_eq!(text.placeholder, "Why?");
        let toggle = rows[3].input.as_ref().unwrap();
        assert_eq!(toggle.kind, InputKind::Toggle);
        assert_eq!(toggle.choices[0].value, "yes", "valueOn");
        assert_eq!(toggle.value_off, "false", "valueOff defaults to false");
        assert_eq!(toggle.value, "false", "off until it is switched on");
        let vote = &rows[4].buttons[0];
        assert_eq!(vote.title, "Vote");
        assert_eq!(vote.action.as_ref().unwrap()["verb"], "vote");
    }

    #[test]
    fn picking_choices_follows_single_multiple_and_toggle_rules() {
        let rows = rows_for_attachments(&adaptive(poll_card()), "");
        let multi = rows[1].input.clone().unwrap();
        assert_eq!(multi.selected("b"), [false, true, false]);
        assert_eq!(
            multi.picked("b", 0),
            "a,b",
            "kept in the order of the choices"
        );
        assert_eq!(multi.picked("a,b", 1), "a");
        assert_eq!(multi.picked("", 2), "c");
        assert_eq!(multi.picked("b", 9), "b", "no such choice");
        let mut single = multi.clone();
        single.multi = false;
        assert_eq!(single.picked("b", 2), "c");
        assert_eq!(single.picked("c", 2), "c", "a radio does not switch off");
        let toggle = rows[3].input.clone().unwrap();
        assert_eq!(toggle.selected("false"), [false]);
        assert_eq!(toggle.picked("false", 0), "yes");
        assert_eq!(toggle.selected("yes"), [true]);
        assert_eq!(toggle.picked("yes", 0), "false");
    }

    /// The shape of a Linear issue card (made up content): a wide and a narrow copy of the title,
    /// a title that opens the issue, status, assignee and priority in an area grid, 16 px icons
    /// with a dark theme copy.
    fn issue_card() -> Value {
        let icon = |name: &str| {
            json!({"type": "Image", "url": format!("https://example.com/{name}.png"), "width": "16px", "height": "16px",
                "themedUrls": [{"url": format!("https://example.com/{name}.png")}, {"theme": "Dark", "url": format!("https://example.com/{name}-dark.png")}]})
        };
        let labelled = |area: &str, label: &str, icon: Value, value: &str| {
            json!({"type": "Container", "grid.area": area, "items": [
                {"type": "TextBlock", "text": label, "size": "small"},
                {"type": "ColumnSet", "columns": [
                    {"type": "Column", "width": "auto", "items": [icon]},
                    {"type": "Column", "width": "4px", "items": []},
                    {"type": "Column", "width": "stretch", "items": [{"type": "TextBlock", "text": value, "isSubtle": true}]}
                ]}
            ]})
        };
        json!({
            "type": "AdaptiveCard",
            "body": [
                {"type": "TextBlock", "text": "Created ABC-1", "wrap": true},
                {"type": "Container", "targetWidth": "atLeast:Standard",
                    "selectAction": {"type": "Action.OpenUrl", "url": "https://example.com/issue/ABC-1"},
                    "items": [{"type": "TextBlock", "text": "ABC-1 Fix the login page", "color": "accent", "maxLines": 1}]},
                {"type": "Container", "targetWidth": "atMost:Narrow",
                    "selectAction": {"type": "Action.OpenUrl", "url": "https://example.com/issue/ABC-1"},
                    "items": [{"type": "TextBlock", "text": "ABC-1 Fix the login page (narrow)", "color": "accent"}]},
                {"type": "Container", "targetWidth": "atLeast:Standard",
                    "layouts": [
                        {"type": "Layout.AreaGrid", "targetWidth": "atMost:Narrow", "columns": [100], "areas": [{"name": "status"}]},
                        {"type": "Layout.AreaGrid", "columns": ["120px", "120px", "120px"], "areas": [
                            {"name": "priority", "column": 3}, {"name": "status", "column": 1}, {"name": "assignee", "column": 2}
                        ]}
                    ],
                    "items": [
                        labelled("status", "Status", icon("todo"), "Todo"),
                        labelled("assignee", "Assignee", icon("avatar"), "Sam"),
                        labelled("priority", "Priority", icon("high"), "High"),
                        {"type": "TextBlock", "text": "outside the grid"}
                    ]},
                {"type": "Container", "targetWidth": "atMost:Narrow", "items": [{"type": "TextBlock", "text": "narrow facts"}]}
            ],
            "actions": [{"type": "Action.OpenUrl", "title": "Open issue", "url": "https://example.com/issue/ABC-1"}]
        })
    }

    #[test]
    fn a_responsive_issue_card_is_drawn_once_at_the_standard_width() {
        let rows = rows_for_attachments(&adaptive(issue_card()), "");
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        // The narrow copies are left out; the title opens the issue.
        assert_eq!(
            texts
                .iter()
                .filter(|t| t.contains("Fix the login page"))
                .count(),
            1,
            "{texts:?}"
        );
        assert!(
            texts.contains(&"[ABC-1 Fix the login page](https://example.com/issue/ABC-1)"),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t.contains("narrow")), "{texts:?}");
        // The grid is one row of three cells, in column order, each its label, value and icon.
        let grid: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::Columns).collect();
        assert_eq!(grid.len(), 1, "{rows:?}");
        let cells = &grid[0].cells;
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0].text, "Status\n\nTodo");
        assert_eq!(cells[1].text, "Assignee\n\nSam");
        assert_eq!(cells[2].text, "Priority\n\nHigh");
        assert_eq!(
            cells[0].image.as_deref(),
            Some("https://example.com/todo.png")
        );
        assert_eq!(
            cells[0].image_dark.as_deref(),
            Some("https://example.com/todo-dark.png")
        );
        assert_eq!(cells[0].image_px, 16);
        assert_eq!(cells[0].stretch, 0.0, "120px is a fixed width");
        // What the grid does not place follows it.
        assert!(texts.contains(&"outside the grid"));
        assert!(rows.iter().any(|r| r.kind == Kind::Actions));
    }

    #[test]
    fn target_widths_are_read_as_the_card_schema_says() {
        for (t, shown) in [
            ("", true),
            ("standard", true),
            ("Wide", false),
            ("atLeast:narrow", true),
            ("atLeast:Wide", false),
            ("atMost:Standard", true),
            ("atMost:veryNarrow", false),
            ("something new", true),
        ] {
            assert_eq!(fits_width(t), shown, "{t}");
        }
    }
}
