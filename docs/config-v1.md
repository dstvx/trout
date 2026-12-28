# Trout configuration v1

The desktop build reads `trout/trout.conf` under an absolute XDG_CONFIG_HOME or, as fallback, `$HOME/.config`. Missing files select defaults. A regular UTF-8 file may contain at most 1 MiB. Each trimmed line contains one case-sensitive option followed by whitespace and a value. Blank lines and lines starting with # are ignored. There are no trailing comments, variable expansions, quoting rules or includes. The last value for a repeated option or chord wins. A failed settings reload retains the previous settings. The separate palette file follows its own rules below.

Within v1, existing accepted spellings and their meanings remain supported. New options are additive. Breaking syntax or meaning changes require a new schema version and migration notes. Tests load the [compatibility fixture](../tests/fixtures/v1/trout.conf) and the [shipped example](../packaging/trout.conf). This policy covers settings, excluding experimental compile-time flags and the Rust library API.

Boolean values are yes, on, true, no, off and false. A fraction is a finite number from 0 to 1, rounded to the nearest 8-bit value.

| Option | Default | Values |
|---|---|---|
| smooth_cursor | yes | Boolean, legacy cursor_trail accepted |
| hide_mouse_while_typing | yes | Boolean |
| visual_bell | yes | Boolean |
| command_notifications | yes | Boolean, requires notification support |
| notification_seconds | 10 | Unsigned 64-bit seconds |
| confirm_close | busy | always, busy, never. True values select busy, false values select never |
| close_prompt | Close Trout? | One to 256 UTF-8 bytes of printable, single-cell characters |
| confirm_paste | auto | auto or Boolean |
| osc52_write | no | Boolean |
| background_opacity | 1 | Fraction |
| background_tint | 0 | Fraction |
| tint_color | #111111 | Six hexadecimal digits with optional # |
| background_image, watermark | none | none or an absolute or config-relative PNG path with the wallpaper feature |
| watermark_opacity | 0.14 | Fraction |
| underline_thickness | 0 | 0 for automatic, 1 through 12 pixels otherwise |
| underline_exclusion | yes | Boolean |
| map | No overrides | Chord followed by action |

A mapping uses at least one distinct modifier from Ctrl, Shift, Alt, Super joined with + and one key. Keys include single characters, Enter, Space, Plus, Minus, PageUp and PageDown. Modifier and named key case is ignored. Actions are unbind, palette, find, hints, unicode, previous_prompt, next_prompt, output, command, reload, motion, alerts, bell, live, new_window, copy, paste, zoom_in, zoom_out, zoom_reset, page_up and page_down.

Paste confirmation covers payloads larger than 4096 bytes or containing CR or LF. Auto skips these prompts when the application has enabled bracketed paste. The explicit yes setting still checks that size or multiline condition.

The optional sibling `colors.conf` accepts color0 through color15, cursor, selection_foreground and selection_background, each followed by #RRGGBB. Unrecognized lines are ignored. Removing the file restores defaults on reload. Read errors retain existing colors on reload. Palette changes to already stored cells depend on the palette-tracking build option.
