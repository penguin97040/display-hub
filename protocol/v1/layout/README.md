# The rules for a Custom layout page

A page of kind `layout` holds a few kinds of part that flow down the page. The app's preview and the simulator place them with `crates/hub-protocol/src/layout.rs`, and the display with `firmware/components/dh_core/src/dh_layout.c`. The files here hold the right answers for both, so the two can't drift apart.

- `*.json`: where each part goes (**sizing files**).
- `limits/*.json`: what is accepted and what is refused (**limit files**).

The numbers in the sizing files were worked out by hand from the rules below, not copied from what the code gave. If a file and the code disagree, find out from the rules which is wrong.

## Sizing files

Every number outside `layout` is a whole number, and every member is always present.

| Member | Meaning |
| --- | --- |
| `about` | What the file is for |
| `width`, `height` | The space the page has |
| `layout` | The page's `data`, as a display gets it |
| `scrolls` | Whether the page scrolls |
| `laid_height` | How high all the parts are together |
| `spots` | One entry for each part, in the order they are written: a part, then the parts inside it, then the next part. Rows, columns and boxes have one too |

A spot has `type`, `x`, `y`, `w`, `h`, `size`, `strong` and `lines`. `x` and `y` are from the top left of the space. `size` and `strong` are the font after any step down (`0` and `false` for a part without words). `lines` holds the words of each line (empty for a part without words).

**The pretend font.** Every letter, spaces included, is half its size wide. A letter is one Unicode code point. A line is its size plus a quarter of it high, rounded down: 20 for size 16, 25 for 20, 30 for 24, 32 for 26, 37 for 30, 47 for 38, 60 for 48, 75 for 60, 90 for 72 and 110 for 88. Regular and semibold are the same.

## Limit files

Each has `about` and `cases`. A case has a `name`, `data` (the page's `data`), and what each side says:

- `display`: `ok`, `bad_data` or `unknown_kind`, the same words the vectors use;
- `hub`: `ok` or `refused`. A hub is stricter than a display: it also refuses a field a part doesn't have, `width` on a part that isn't directly in a row, and a part without its `text`, `value` or `percent`.

## Reading a layout

1. A field may be left out or `null`, unless it is `type` or `parts`. A display reads a missing `text`, `value` or `percent` as `null`, which means "not known".
2. A display ignores a field it doesn't know. `width` on a part that isn't directly in a row is checked and then ignored; a row has no `width` at all, so there it is an unknown field.
3. A whole number may be written with a fraction of zero (`2.0`).
4. Every list of parts, at the root too, has at least one part.
5. Words follow the usual text rules: no control or hidden characters, no space at either end, Unicode NFC.
6. The parts are read in the order they are written, a part's own fields (and the length of its list) before the parts inside it. For each part, first its `type`, then the number of parts so far and the nesting, then its fields. **The first problem decides**: an unknown `type` is `unknown_kind`, and everything else is `bad_data`. A `type` that is missing or isn't a string is `bad_data`.

## Placing

All sizes are whole pixels, and every division rounds down. A width that would be below 0 is 0.

1. **Down the page.** Parts at the root, in a column and in a box go one under the other, each with the full width, with `gap` between them. The gap is 12 at the root and in a row, and 4 in a box or column, unless the layout says.
2. **A box** is 26 higher than its parts: 13 at each side, for a 1-pixel outline and 12 of space. Its parts are 26 narrower and start 13 in, or half the box's width if that is less.
3. **A row**: take its gaps from its width. Then, from left to right, give each `"fit"` part its natural width, but never more than what is left after keeping 48 for every other part that has no width yet, shares included. Then divide what is left by share. The last part with a share takes the remainder. A part without a `width` has one share.
4. **Natural width.** Words and numbers: the width of all their words on one line, at the size asked for. A bar: 48. A column: its widest part. A box: its widest part plus 26. A row: its parts and its gaps.
5. **In a row** the parts go side by side, `gap` apart. The row is as high as its tallest part. `top` puts the others at the top, `middle` half the difference down, and `bottom` all of it. Nothing is stretched. A part never starts beyond the row's right-hand edge.
6. **A bar** is 12 high, or 8 when `thin`.
7. **Text** is drawn at the first font in its list (below) at which its longest word fits. If none does, it is drawn at 16 and the word is split. Wrapping alone never makes text smaller.
8. **A number** is drawn at the first font in its list at which all of it fits on one line. If none does, it is drawn at 16 and wraps like text.
9. **If the parts are higher than the space**, the page scrolls: everything is placed once more, 10 narrower, and that is the answer even if it would now fit.

A very narrow space, even one of width 0, still takes at least one letter a line (see [Lines](#lines)), so a 280-character text can wrap to 280 lines. `y`, `h` and `laid_height` can then be far larger than any screen: hold them in 32-bit integers.

### Fonts and steps

There are only the display's own twelve fonts, and a step never changes regular to semibold or back. **There is no semibold 24 and no regular 26**, so 24 is in one list and 26 in the other.

| Asked for | Fonts tried, in order |
| --- | --- |
| `small` | regular 16 |
| `body` | regular 20, 16 |
| `large` | regular 24, 20, 16 |
| `small-bold` | semibold 16 |
| `body-bold` | semibold 20, 16 |
| `title` | semibold 26, 20, 16 |
| 88, 72, 60, 48, 38 or 30 (numbers only) | semibold 88, 72, 60, 48, 38, 30, 26, 20, 16, starting at the one asked for |

Text and numbers use the same lists. Only the test differs: a text's longest word, or a number's whole line. The files `longest-word`, `split-word`, `number-steps` and `number-wraps` check them.

### Lines

Words can break after a space or any of `,` `.` `;` `:` `-` `_` `)` `]` `}`. A **word** is what lies between two such places, with its break character. Spaces at the end of a line or a word never count towards its width.

- A line takes each next word for as long as the line fits.
- A word that is too wide for a whole line starts on a new line. That line takes letters for as long as they fit, but always at least one, and the rest goes on to the next. Other words may follow it on its last line.
- A space never starts a line: it stays at the end of the line before, however long that is.
- Spaces at the end of a line are left out of `lines`.

### A number's words

- The value to its `decimals` (0 unless said), rounded as C's `printf` does: to the nearest, and exactly halfway to the even digit. No separators between thousands.
- A minus sign goes first, before the prefix: `-$5`. A value that rounds to zero has none.
- The prefix sits tight against the digits.
- The unit follows after a space, or tight when it is just `°` or `%`.
- `null` is `–` alone, without prefix or unit. So is a text that is `null`. Both are drawn in the `quiet` colour, whatever the layout asks for.

A bar is filled to its `percent` in tenths: the value, as a double (64-bit floating point), is multiplied by 10 and then rounded to the nearest whole number, exactly halfway going up. So 8.35 gives 84 tenths.
