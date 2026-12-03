# The kit of the applications of Dolton

Read this page before you write or change the page of an application. With the kit, your
page looks as the other applications of the workspace, in light and in dark, and you
write almost no code.

## The four rules

1. Link the kit, and nothing else from another address:
   `<link rel="stylesheet" href="kit/kit.css">` and `<script src="kit/kit.js" defer></script>`.
2. Write no colour, no font and no size of your own. Use the parts and the classes below.
   When you need a colour, use a token: `var(--ink)`, `var(--soft)`, `var(--line)`.
3. Use a part before you write your own HTML: `<k-board>` for things that move through
   stages, `<k-table>` for a list of things with fields.
4. Write no sentence on the page that explains the page. A label is a word or two.

## A whole page

```html
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Deals</title>
<link rel="stylesheet" href="kit/kit.css">
<script src="kit/kit.js" defer></script>

<k-app title="Deals" new="New deal" filter="segment" collection="deals">
  <k-board group="stage" groups="Lead,Talking,Trial,Won" states="Trial:wait,Won:ok"
           card-title="name" card-text="note" card-who="owner" card-tags="segment" card-value="value"
           detail="name:Name, stage:Stage:state, owner:Owner:who, value:Value:money, segment:Segment:tags, note:Note:text"></k-board>
</k-app>
```

The records are the records of the application, in the collection that `collection`
names. You write them with the tool `put_record`; a person changes them on the page. Each
record is an object, for example `{"name": "Harbor Clinic", "stage": "Lead", "value": 18000}`.

## The parts

**`<k-app>`** is the frame: the title, the count, Find, the button for a new record, and
the filters. It holds one part.

| Attribute | What it is |
| --- | --- |
| `title` | The name on the page. |
| `collection` | The collection of records. The default is `items`. |
| `new` | The words of the button for a new record, as `New deal`. |
| `filter` | A field: the page gets one filter for each value of it. |

**`<k-board>`** shows one column for each value of a field. A person moves a card to
another column, and the record changes.

| Attribute | What it is |
| --- | --- |
| `group` | The field that the columns are made from, as `stage`. |
| `groups` | The columns, in order: `Lead,Talking,Trial,Won`. |
| `card-title`, `card-text` | The fields for the two texts of a card. |
| `card-who`, `card-tags`, `card-value` | The fields for the owner, the tags and the amount of a card. Each one is optional. |
| `states` | The dot of a column: `Trial:wait,Won:ok`. |
| `detail` | The fields of the record that opens beside the board. |

**`<k-table>`** shows one row for each record. A click on a column sorts. A click on a
row opens the record beside the table.

| Attribute | What it is |
| --- | --- |
| `columns` | The columns: `field:Label:kind`, with commas between them. |
| `detail` | The fields of the open record, in the same form. The first one is its title. |
| `states` | The values of a field of the kind `state`, in order, each with its dot. |

## The kinds of a field

A field with no kind is a short text.

| Kind | What it shows |
| --- | --- |
| `state` | A dot and a word. The values and their dots come from `states`. The dots: none (grey), `ok` (green), `wait` (amber), `bad` (red). |
| `who` | A person (a round mark) or an agent (a square mark). Write the name of the agent or of the person. |
| `money` | An amount in dollars. Write a number. |
| `tags` | Small labels. Write the words with commas between them. |
| `text` | A long text, below the fields of the open record. |
| `change` | Who changed the record last, and when. Use the field name `_changed`. Dolton writes it. |

## Your own HTML

When no part fits, write HTML with the classes of the kit. Keep the frame `<k-app>` when
you can; without it, give `<body>` your own layout.

- Buttons: `k-btn`, with `main` for the one main action of the page, or `quiet`.
- Fields: `k-input`, `k-select`, `k-area`.
- Small parts: `k-chip` (a filter), `k-tag`, `k-dot` (with `ok`, `wait`, `bad`), `k-state`,
  `k-who` (with `agent`), `k-num` (numbers in a column), `k-soft`, `k-faint`.
- Boxes: `k-card`, `k-col`, `k-table`, `k-detail`, `k-fields`, `k-section`, `k-empty`.
- Tokens: `--page`, `--raised`, `--sunk`, `--hover`, `--ink`, `--soft`, `--faint`,
  `--line`, `--line2`, `--inverse`, `--inverse-ink`, `--ok`, `--wait`, `--bad`, `--r`.

The page reads and writes its records at these addresses, relative to the page:
`GET api/records/<collection>`, `PUT` and `DELETE api/records/<collection>/<key>`, and
`GET api/history/<collection>/<key>` for the changes of one record. With `?app=<the title or the id
of another application of the workspace>` the two `GET` addresses read the records of
that application: the data are the team's, and a page can be a view of the data of
many applications. A page writes its own records only.

## Before the people see it

For a page that people use already, call `start_draft`, change the draft, open its
address in a browser and look at it in light and in dark, then call `publish_draft`.
