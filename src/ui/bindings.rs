//! User bindings are sparse overrides. An unbound chord goes to the PTY.
#[derive(Clone)]
pub struct Binding {
    pub mods: u8,
    pub key: char,
    pub command: char,
    pub label: String,
}
pub fn parse(value: &str) -> Option<Binding> {
    let mut fields = value.split_ascii_whitespace();
    let label = fields.next()?;
    let command = match fields.next()? {
        "unbind" => '\0',
        "palette" => 'p',
        "find" => 'f',
        "hints" => 'h',
        "unicode" => 'u',
        "previous_prompt" => 'k',
        "next_prompt" => 'j',
        "output" => 'o',
        "command" => 'y',
        "reload" => 'r',
        "motion" => 't',
        "alerts" => 'n',
        "bell" => 'b',
        "live" => 'l',
        "new_window" => 'w',
        "copy" => 'c',
        "paste" => 'v',
        "zoom_in" => '+',
        "zoom_out" => '-',
        "zoom_reset" => '0',
        "page_up" => '[',
        "page_down" => ']',
        _ => return None,
    };
    if fields.next().is_some() {
        return None;
    }
    let mut keys = label.split('+');
    let last = keys.next_back()?.to_ascii_lowercase();
    let key = match last.as_str() {
        "enter" => '\r',
        "space" => ' ',
        "plus" => '+',
        "minus" => '-',
        "pageup" => '\u{e000}',
        "pagedown" => '\u{e001}',
        _ if last.chars().count() == 1 => last.chars().next()?,
        _ => return None,
    };
    let mut mods = 0;
    for m in keys {
        let bit = match m.to_ascii_lowercase().as_str() {
            "ctrl" => 1,
            "shift" => 2,
            "alt" => 4,
            "super" => 8,
            _ => return None,
        };
        if mods & bit != 0 {
            return None;
        }
        mods |= bit;
    }
    (mods != 0).then_some(Binding {
        mods,
        key,
        command,
        label: label.into(),
    })
}
#[test]
fn binding_syntax() {
    assert_eq!(parse("Ctrl+Alt+F find").unwrap().mods, 5);
    assert!(parse("Ctrl+Ctrl+K paste").is_none());
    assert!(parse("a paste").is_none());
    assert!(parse("Ctrl+F bogus").is_none());
}
