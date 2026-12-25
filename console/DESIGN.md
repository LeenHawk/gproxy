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
- **Yellow means set.** Reserve yellow for a
  lit route, a chosen point. It is never a status and never decoration.
- Everything else is ink on panel, divided by rules. No cards, shadows,
  gradients or pills.

## Tokens

| Role | Light | Dark |
| --- | --- | --- |
| panel (page) | #FAFBF9 | #141A18 |
| sheet (tables, forms) | #FFFFFF | #1B2220 |
| ink | #17201D | #E3EAE5 |
| ink-2 (secondary) | #4C5953 | #A0AEA7 |
| rule | #D4DAD5 | #35403B |
| set (selection fill) | #FFD12E, ink text | #F2C22B, dark text |
| clear / caution / fault | #196C4B / #914D00 / #B3261E | #5CC095 / #E79A4B / #F2857B |
| focus | #1F5FC4 | #8AB8FF |

Series: blue, rust, teal, plum, olive, then grey for the rest. A status always
has a shape and a word next to its colour.

Use Noto Sans for text and Noto Sans Mono for identifiers and JSON. Tables,
charts and the tablet rail use the 87.5% width of Noto Sans. Latin and Cyrillic are packaged in full. For Chinese
only the characters of the interface text are packaged, as Noto Sans SC and TC
subsets chosen by the interface language. Other Han characters, such as names
typed by users, use system fonts such as Noto, Source Han,
PingFang, YaHei or JhengHei. README.md explains how to refresh the subsets.

Use 12px for axis and column labels, 13px for hints and field labels, 14px for
tables, 15px for body text, 16px for sections and 23px for desktop page headings. Use
weights 400 and 600 and tabular figures for numeric columns.

## Structure

The desktop sidebar pairs short labels with Lucide icons and uses a neutral
selection background. Below 720px, open the navigation sheet from the top
bar. Keep language and theme within reach, and leave the bottom edge free
for an unpublished draft.

- **Watch**: Overview, Requests, Usage, Billing
- **Route**: Providers and their credentials, Models
- **Access**: Users, API keys, Organizations
- **System**: Settings, scheduling, policies, prices and history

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

- Tokens: sign-in uses a username and password after initial admin setup. The session token
  stays in this tab. In the app the host adds it, so there is no sign-in.
- 403 names the missing permission, for the affected part of the page only.
- Destructive actions say what stops working. Secrets are shown once.
- Tables become labelled rows below 720 px of their own width. Rows are 34 px
  with a mouse and 44 px with touch.
- Charts are readable by keyboard and have a table with the same numbers.
- Motion: route lighting only, 120 ms, off with reduced motion.

## Accessibility

These design targets follow WCAG 2.2 AA for all four languages.

- Aim for at least 4.5:1 contrast for text, including on hover, and 3:1 for
  control borders, marks and focus outlines. On yellow the outline is ink.
  `prefers-contrast: more` darkens secondary text and rules. In forced colours
  the selected item uses the system highlight.
- A page change puts the focus on the page heading. A dialog starts at its first
  field and returns the focus to the control that opened it, including a menu.
  A rejected form moves to the first invalid field.
- A busy button keeps the focus and says that it is busy.
- A confirmation is an alert dialog, so its consequence is read with its title.
- Copying, loading more rows, draft changes and messages go through one live
  region. An open dialog has its own copy, because the page behind it is inert.
  Success disappears after 6 seconds. A caution or fault stays until dismissed.
- Tables name each row by its primary cell. When the rows are stacked, the
  sortable columns stay visible as buttons above them.

## Checked against habit

Keep account names and destinations visible on each route. Keep navigation labels beside their icons. Keep the
overview focused on actionable issues. Show a single status line when all
checks pass.

## Provider and usage views

A channel determines the fields and authentication methods on a provider. Choose
it once when adding the provider. Connection revisions belong to that provider
and are used internally for draft review and rollback. System settings are
separate from routing. Language and appearance are icon controls.

The usage ledger separates uncached input, cache reads, cache writes and output.
Reasoning is included in output. Cache lifetimes are details of the write total.
Show the reported zeros, leave unknown quantities blank or marked with a dash,
and identify partially loaded time ranges. Group by actual service tier and
compare a single call with its request by ID. The live view refreshes every
30 seconds for up to four loaded pages and slows down for larger selections.

## Provider operation routing

Show the effective operation and the channel default from the gateway's
routing preview. The upstream model selector previews how the channel serves
that model. It does not narrow an override to that model. Distinguish a
local catalog response from a native vendor call. Use the actual destination
for endpoint edits and distinguish HTTP, streamed HTTP and socket variants.

Keep shared rule definitions in System. Let the provider select, order and
pause its bindings in place. Warn before editing a definition used by other
providers. A routing decision and its rewrites must agree with the published
revision selected for that request.

## Editing a provider

Open on the model mapping and credential view. Use one set of column headers,
let long model names wrap, and keep the public name and upstream ID side by
side. The import menu combines upstream selection and bulk paste on narrow
screens. Settings stay mounted across tab switches to preserve edits.
The provider list also links to the shared credential index.

Keep routing pools separate from the network client pool. A client profile owns its
proxy. Show one selector per provider or credential with the inherited name
and the public address of the effective proxy. A provider can use a published route during setup. After setup,
create or edit shared entries in a dialog next to the selector. Only the
public proxy address and an opaque revision belong in the draft.

Show provider-specific rules above broader rules in Upstream limits. New
rules here count across the provider by default. Label shared rules before
editing them. Keep the global list in Limits and budgets. OAuth application
changes apply immediately and a new client secret is shown once.

Choose a channel in a searchable dialog over the provider list. Open credential
details in place so closing them returns to the same list or unfinished model
edit. Keep the direct credential URL available. When adding a credential, put
the provider and secret in one form. Switching providers clears the secret.

Use a searchable popover for long lists and multi-select fields. Filtering keeps
the selection. Show selected items in selection order, including IDs absent from
the current list. Enter chooses the highlighted option. Escape closes only the
topmost layer. Keep short, fixed choices easy to scan without a search step.
