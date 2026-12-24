# gpmux Console design

## Who and what for

One operator of a gateway that switches model requests between upstream
accounts. They come for one of four questions:

1. Does everything work, and if not, which account or model?
2. Where does a public model go, and who serves it?
3. What happened to this request?
4. Change something without breaking running traffic.

The console answers with records the gateway has. It never estimates, and says
how far back the loaded records reach. An unknown quantity is a dash, not zero.

## Idea

gpmux is an interlocking: many tracks in, many tracks out, and a set route
between them. Railway signal boxes solved the display of that problem with a
pale grey-green panel, black track lines, a set route lit in yellow and a fault
in red. The console borrows the grammar, not the costume:

- **Track map** (signature, on Overview): public model, provider, credential as
  three columns joined by angled tracks. Width is the share of calls. A
  configured but unused route is a thin line, a disabled one is broken.
  Pointing at any stop lights its complete route.
- **Yellow means set.** Only the selected thing is yellow: the current page, a
  lit route, a chosen point. It is never a status and never decoration.
- Everything else is ink on panel, divided by rules. No cards, shadows,
  gradients or pills.

## Tokens

| Role | Light | Dark |
| --- | --- | --- |
| panel (page) | #E8ECE7 | #141A18 |
| sheet (tables, forms) | #F8FAF7 | #1B2220 |
| ink | #17201D | #E3EAE5 |
| ink-2 (secondary) | #4C5953 | #A0AEA7 |
| rule | #C5CDC6 | #35403B |
| set (selection fill) | #FFD12E, ink text | #F2C22B, dark text |
| clear / caution / fault | #1B7350 / #9A5200 / #B3261E | #5CC095 / #E79A4B / #F2857B |
| focus | #1F5FC4 | #8AB8FF |

Series: blue, rust, teal, plum, olive, then grey for the rest. A status always
has a shape and a word next to its colour.

Type: Sofia Sans (DIN-like, with Cyrillic) for text, its Semi Condensed cut for
tables and labels, JetBrains Mono for identifiers and JSON. Han text uses the
system face of the interface language. Sizes 12, 13, 14, 16, 22. Tabular figures
in every column. Radius 2. Spacing 4, 8, 12, 16, 24, 40.

## Structure

    desktop >= 1080          tablet 720-1079       phone < 720
    +------+-------------+   +--+-------------+    +-------------+
    | nav  | title  tools|   |ic| title  tools|    | title   ... |
    | 200  |-------------|   |92|-------------|    |-------------|
    |      | content     |   |  | content     |    | content     |
    |      |             |   |  |             |    |-------------|
    |      | draft bar   |   |  | draft bar   |    | 4 tabs+More |
    +------+-------------+   +--+-------------+    +-------------+

- **Watch**: Overview, Requests, Usage, Billing
- **Route**: Providers, Credentials, Channels, Configuration
- **Access**: Keys, Organizations

Overview: attention list, track map, recent requests plotted by time and
duration, allowances. On a narrow screen the map becomes one vertical line per provider
with its models as stops.

Requests: scatter (time, log duration) over a filterable table. A request page
shows one time axis shared by the client exchange and each upstream attempt.

Usage: stacked columns, whose legend is the breakdown table. Coverage of the
loaded records is stated under the chart.

Configuration is a draft held in the tab. Provider, model and setting forms
write into it, a bar shows the number of changes, and one review page shows the
difference, the gateway's preview and asks for a reason. If another revision was
published meanwhile the draft is merged, and overlapping edits are listed.

## Behaviour

- Tokens: the operator token is exchanged once and dropped. The session token
  stays in this tab. In the app the host adds it, so there is no sign-in.
- 403 names the missing permission, for the affected part of the page only.
- Destructive actions say what stops working. Secrets are shown once.
- Tables become labelled rows below 720 px of their own width. Rows are 34 px
  with a mouse and 44 px with touch.
- Charts are readable by keyboard and have a table with the same numbers.
- Motion: route lighting only, 120 ms, off with reduced motion.

## Checked against habit

Dropped while planning: a row of large number tiles (counts say little without a
question), bezier sankey ribbons (hide which account serves a call), coloured
status pills in each row (only exceptions deserve colour), sidebar icons in
tinted squares.
