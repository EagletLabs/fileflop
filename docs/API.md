# Using Fileflop from a script

A script or another program can use Fileflop as you with a **key for other programs**. A key works with what you
may see and do at that moment, and never with more: when an admin switches your account off, or it is past its
last day, your keys stop working too.

## Making a key

In Fileflop, open My settings, find "API keys" and press "New API key". Give it a name (the program it is
for), choose "Read" or "Read and write", and if you like a last day. (An agent gets its key with "Connect an agent":
it sees only what you let it into and works only at `/mcp`, see [Agents](#agents-mcp).) The key is shown once, right after it
is made: copy it then. Fileflop keeps only a scrambled form of it and can't show it again. A lost key is revoked
("Revoke") and replaced by a new one. A person can have up to 20 keys, agents' and scripts' together; an admin sees everyone's keys (never the
keys themselves) on the Keys page of the control panel and can end any of them.

## Sending it

The key goes in one header, on every request:

    Authorization: Bearer ffk_…

Never in the address and never in a cookie. No sign-in and no cookie are needed. Every request that changes
something (a POST) also carries the header `X-Fileflop: 1`, as the page's own requests do; without it the answer is
`403 Refused.`

What a key can't do, whatever its kind: make, list or end keys, change a password, anything in the control panel,
sign in or out. Those need the page. A look-only key is refused every change. A wrong or ended key gets `401`;
five of those from one address in a minute make that address wait a minute (also for passwords).

## The requests that matter

In these examples Fileflop is at `https://files.example.com`. Paths start at the top of a place with `/`. The
answers are JSON; `jq` picks out what is wanted.

```sh
FF=https://files.example.com
KEY=ffk_…                      # your key
```

**Your places** (your own files, shared sections, mounts, folders shared with you) and who you are:

```sh
curl -s -H "Authorization: Bearer $KEY" "$FF/api/state" | jq '{me: .me.name, places: [.roots[] | {id, name, kind, writable}]}'
```

Every other request names a place by its `id`. Your own files are the one of kind `Home`:

```sh
ROOT=$(curl -s -H "Authorization: Bearer $KEY" "$FF/api/state" | jq -r '.roots[] | select(.kind == "Home") | .id')
```

**Upload a file** into a folder (`dir`). A name that is taken is never overwritten: the new file is then called
`report (2).txt`. Write a space in `name` or `dir` as `%20`. `sub=Trip/Day%201` puts it into folders inside
`dir`, made where they aren't there yet. The answer holds the notes of the place (`meta`); add `notes=no` when you
send many files and don't read them. With `once=` (a name of your own for this one upload: exactly 22 letters and digits) a
request sent again after a lost answer gets the first answer and stores nothing twice, for 24 hours; while the first
try is still arriving the answer is 503. The same `once=` with another place, folder, `sub`, name or size answers 409
and stores nothing. At most 10,000 of these answers are kept for a person, the oldest going first; those younger than an hour are all
kept.

```sh
curl -s -H "Authorization: Bearer $KEY" -H "X-Fileflop: 1" --data-binary @report.txt "$FF/api/upload?root=$ROOT&dir=/&name=report.txt" | jq -r .text
```

**A big file onto FTP, S3 or SMB storage** goes the same way: `upload/start?mount=…&path=…&name=…&size=…&changed=…`,
the pieces, then `finish`. The server holds the file and passes it on: `finish` answers 202 with `passed` and `size`
while it does, and is asked again until it answers 200 or why not. It goes on without being asked.

**A big file in pieces** that goes on where it stopped: `upload/start` (the same `root`, `dir`, `name`, `sub`, with
`size` in bytes and any number as `changed`) answers `{"id":…,"have":…}`: the bytes the server has. Send the rest
in pieces to `upload/piece?id=…&at=<have>` (each answers the new `have`; a piece at another offset gets 409 and
`have`), then `upload/finish?id=…`. Asked again with the same name, size and `changed`, `start` gives the same
upload, so a script that broke off goes on from `have`. `upload/drop?id=…` forgets it, and answers `null`, or a sentence
when a stopped send to external storage may have left half of the file under a name there. Unfinished ones go after
three days.

```sh
H=(-H "Authorization: Bearer $KEY" -H "X-Fileflop: 1")
ID=$(curl -s "${H[@]}" -X POST "$FF/api/upload/start?root=$ROOT&dir=/&name=film.mov&size=$(stat -c %s film.mov)&changed=1" | jq -r .id)
curl -s "${H[@]}" --data-binary @film.mov "$FF/api/upload/piece?id=$ID&at=0"   # or one piece at a time
curl -s "${H[@]}" -X POST "$FF/api/upload/finish?id=$ID" | jq -r .text
```

**Make a folder**, and **move** things into it:

```sh
curl -s -H "Authorization: Bearer $KEY" -H "X-Fileflop: 1" -d "{\"root\":\"$ROOT\",\"op\":{\"NewFolder\":{\"dir\":\"/\",\"name\":\"Reports\"}}}" "$FF/api/op"
curl -s -H "Authorization: Bearer $KEY" -H "X-Fileflop: 1" -d "{\"root\":\"$ROOT\",\"op\":{\"Move\":{\"paths\":[\"/report.txt\"],\"target\":\"/Reports\"}}}" "$FF/api/op" | jq -r .text
```

**List a folder:**

```sh
curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/list" --data-urlencode "root=$ROOT" --data-urlencode "path=/Reports" | jq -r '.[] | "\(.name)  \(.size) bytes"'
```

**Download a file** (a folder comes as a zip file):

```sh
curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/file" --data-urlencode "root=$ROOT" --data-urlencode "path=/Reports/report.txt" -d mode=download -o copy.txt
curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/file" --data-urlencode "root=$ROOT" --data-urlencode "path=/Reports" -d mode=download -o Reports.zip
```

**All the pages of a Pages, Numbers or Keynote file as a PDF**, made by LibreOffice on the server (where it is
installed and on). While it is being made the answer is 503 with `Retry-After`: ask again; `&ask=1` only says where it
is (`{"state":"ready"}`, `"making"`, or `"failed"` with a `why`).

```sh
curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/as-pdf" --data-urlencode "root=$ROOT" --data-urlencode "path=/Reports/talk.key" --retry 30 --retry-delay 2 -o talk.pdf
```

**Search** by name: `index` gives every file and folder of a place (up to 300,000), and the script picks:

```sh
curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/index" --data-urlencode "root=$ROOT" | jq -r '.[] | select(.name | test("report"; "i")) | .path'
```

**Search inside files** (when an admin has it on): the files of a place holding all the words, each with the line
found (`line` 0 for PDFs and office files). `on` false: it is switched off; `ready` false: the server is still reading
files.

```sh
curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/search" --data-urlencode "root=$ROOT" --data-urlencode "q=budget march" | jq -r '.hits[] | "\(.entry.path): \(.text)"'
```

**Everything starred**, in all your places (each with its place's `root`; `away` names places that can't be read
right now):

```sh
curl -s -H "Authorization: Bearer $KEY" "$FF/api/starred" | jq -r '.items[] | "\(.place): \(.entry.name)"'
```

**Save a new version of a file** that an editor knows (the control panel's Editors page lists them): ask for its
`stamp` and the `editor` (with `dir` and `name`), then send the bytes with the stamp. When the file was changed
since, the answer is 409 with `conflict: "changed"` and nothing is written (`how=overwrite` writes anyway); the old
version goes to the trash. `how=new` makes a new file and is refused when the name is taken; `how=copy` takes a free
name. The answer has the file's new `stamp`.

```sh
INFO=$(curl -s -H "Authorization: Bearer $KEY" -G "$FF/api/edit" --data-urlencode "root=$ROOT" --data-urlencode "path=/Reports/plan.docx")
Q=$(jq -r '"root=\(.root|@uri)&dir=\(.dir|@uri)&name=\(.name|@uri)&editor=\(.editor)&stamp=\(.stamp)"' <<<"$INFO")
curl -s -H "Authorization: Bearer $KEY" -H "X-Fileflop: 1" --data-binary @plan.docx "$FF/api/edit/save?$Q&how=save" | jq .
```

**Move to the trash** (it can be put back on the page):

```sh
curl -s -H "Authorization: Bearer $KEY" -H "X-Fileflop: 1" -d "{\"root\":\"$ROOT\",\"op\":{\"Trash\":{\"paths\":[\"/Reports/report.txt\"]}}}" "$FF/api/op" | jq -r .text
```

Other operations go to `/api/op` the same way: `Rename {path, name}`, `Copy {paths, target}`, `Zip {paths, name}`,
`Unzip {path}`, `Duplicate {paths}`, `Unstar {paths}`. The messages are written down in `crates/shared/src/api.rs` (`Op`).

## Agents (MCP)

An agent connects to `https://files.example.com/mcp` (Model Context Protocol, Streamable HTTP) with a key in the same
header. In My settings press "Connect an agent" and choose for the Scratchpad and each place: no access, read, or read
and write. "Folder…" adds a folder of a place with its own access. For Claude Code:

```sh
claude mcp add --transport http --scope user fileflop https://files.example.com/mcp --header "Authorization: Bearer ffk_…"
```

For Codex, whose own command takes no key, the server is written in its settings (macOS and Linux):

```sh
codex mcp remove fileflop >/dev/null 2>&1; printf '\n[mcp_servers.fileflop]\nurl = "https://files.example.com/mcp"\nhttp_headers = { Authorization = "Bearer ffk_…" }\n' >> "${CODEX_HOME:-$HOME/.codex}/config.toml" && codex mcp list
```

| | Tools |
|---|---|
| Pads | `list_pads`, `read_pad`, `list_pad_headings`, `wait_for_pad_change`, `search_pads`, `create_pad`, `append_to_pad`, `edit_pad`, `replace_pad`, `edit_pad_lines`, `insert_into_pad`, `batch_edit_pad` |
| Pad history | `list_pad_versions`, `read_pad_version`, `restore_pad_version` |
| Files, looking | `list_places`, `list_folder`, `read_file`, `find_files`, `search_files`, `download_file` |
| Files, writing | `create_file`, `edit_file`, `write_file`, `upload_file` |
| Files, organising | `create_folder`, `rename_file`, `move_file`, `copy_file` |
| Files, looking closer | `file_details`, `read_document_text`, `list_comments`, `list_field_sets` |
| Inside documents | `document_tools`, `document_read`, `document_change` |
| Files, describing | `set_tags`, `add_comment`, `set_fields`; for an admin's key also `create_field_set` |

- **Reading pads.** `read_pad` and `list_pad_headings` take `pad`, optional `from_line` and `to_line` (both
  included, starting at 1) and a positive `limit` on lines or headings returned. The earlier bound wins.
  The outline lists top-level Markdown # headings outside code blocks, with their line numbers.
- **Pad history** belongs to the owner. `list_pad_versions` takes `pad` and optional `from` (1 is newest,
  use `next_from` to continue). Give an id as `version` with `pad` to `read_pad_version` (same line options)
  or `restore_pad_version` (also needs the current `changed` and keeps the previous text first).
  Or pass the id as `since_version` to `read_pad`. It shows removed lines with their old number (−) and added
  lines with their current number (+). Ranges then count entries in that list. Versions are snapshots after
  three quiet minutes or ten minutes of typing and on clean shutdown of an edited pad. Older versions thin out.
  Check for a saved copy before clearing a pad. There may be no version for a recent edit.
- **Waiting for typing.** Give `wait_for_pad_change` the `pad` and top-level `changed` from `read_pad`.
  It answers immediately if different, otherwise after an edit or `timeout_seconds` (0–30, default 15).
  The answer gives `different` and the current `changed`. Read again when different. Four waits can run
  together so the server can still handle edits. This uses the same connection and makes no outgoing calls.
- **Changing pads.** Give the pad title or id in `pad` and copy the top-level `changed` from `read_pad` exactly.
  It includes the time, session and revision, so even two edits in a second are distinct. The shorter
  `pad.changed` is still the display time. Read again after a conflict or a session restart.
  `replace_pad` takes `text` (empty clears the text). `edit_pad_lines` takes `new_text` and either `from_line`
  and `to_line` (both included, starting at 1) or `heading` (a unique top-level Markdown heading line such as
  `# RESULT`, kept in place, stopping at the next # heading of any level). `insert_into_pad` takes `before_line`
  and `text`, with 1 for the top and the line count plus one for the end. Whole lines get a separating newline
  where needed. `batch_edit_pad` takes `edits`, an array of 1–100 such line edits or insertions or pairs of
  `old_text` and `new_text`. Each works on the previous result. One failure cancels all edits.
  These tools and `edit_pad` and `append_to_pad` return `lines` and `changed` after the message.
- **A limited key** sees nothing but what you let it into, also through links, and is refused by the rest of the API. A folder
  that is renamed or removed is gone for the key: make a new one. A key for a script works at `/mcp` too and sees
  everything you see.
- **Read here, write there.** Of a place and a folder in it the folder's own access counts in the folder: My files
  "Read" with /Projects "Read and write", or the other way round. `list_places` tells the agent where it may write. When a
  folder that is only read in a place that may be written is renamed or removed, nothing is written in that place any
  more until you make a new key. A key made before this (one access for everything) works as it did.
- **A read-only key** isn't offered the tools that write, and is refused them.
- **Writing** never overwrites someone's change: `write_file` needs the `stamp` that `read_file` gave. Pads change live
  for everyone who has them open, and their history keeps the earlier text. Of a file an agent changes, the text of
  before goes to the trash. No tool deletes or shares.
- **Searching**: `search_files` and `search_pads` look for words. Where an admin set up search by meaning they also give a
  few that are about the same thing, marked `"by": "meaning"` (`GET /api/search` does with `&meaning=1`).
- **Reading and changing the text itself**: text, Markdown and code files up to 2 MB. Not PDFs and
  office files (see "Inside documents") or pictures, and not FTP, S3 or SMB storage.
- **The text of documents**: `read_document_text` gives the text of a PDF, Word, Excel, PowerPoint or OpenDocument file, in
  parts like `read_file` (`from_line`). A scanned PDF has none, and says so.
- **Inside documents**: an agent reads and changes Word, Excel, PowerPoint and PDF files (and their kin) from inside:
  paragraphs, cells and formulas, slides, pages, form fields, comments. `document_tools` says what can be done with a
  file; `document_read` and `document_change` take a list of those calls (`calls`, JSON), done in order on the open document:

  ```json
  { "path": "/Reports/2026.xlsx",
    "calls": [ { "tool": "set_cell", "arguments": { "cell": "B2", "input": "=SUM(B3:B9)" } },
               { "tool": "get_cell", "arguments": { "cell": "B2" } } ] }
  ```

  - The work is done by the command-line programs of WordCraft, GridCraft, DeckCraft and PdfCraft in the image. **Fileflop
    opens and saves; no call names a file.** The program gets a copy of that one file in a scratch folder, none of
    Fileflop's settings, and is stopped afterwards. Tools that open, save, export or bring in files, combine or split
    documents, run scripts or any command by name, sign, print or read pictures (OCR) are closed, because these programs
    run beside everybody's files; so is any tool they get later, until it was looked at. Of the commands of WordCraft and
    DeckCraft only a list is open. So an agent can't put a picture in this way.
  - All calls are checked before anything is opened. When one isn't offered, has an argument that isn't, or has a name or
    range that looks like a path, nothing is done.
  - `document_change` saves in the file's own format when all calls went well. When one fails, nothing is saved and
    the answer says which. It never overwrites someone's change made meanwhile; the version of before goes to the trash,
    and the activity log names the key. A file someone has open in an editor is refused until it is closed.
  - Changed can be: `.docx`, `.docm`, `.dotx`, `.dotm`, `.odt`, `.ott`, `.fodt`, `.rtf`, `.xlsx`, `.xlsm`, `.pptx`, `.potx`, `.ppsx`,
    `.deckcraft` and `.pdf`. Only read: `.doc`, `.xls`, `.xlsb`, `.ods`, `.csv`, `.tsv`, `.ppt`, `.pot`, `.pps` and `.pptm` (`edit_file` changes the
    text of a `.csv`). Not `.odp`, and no file with a password.
  - Limits: a file of 100 MB, 50 calls, 60 seconds, 3 pictures (4 MB) and 400 KB of text in an answer, two documents at
    once per person and four in all. New documents aren't made this way: add one with `upload_file`.
  - Off on the control panel's Features page ("Agents work inside documents"): these three tools aren't there.
- **Organising**: a taken name is refused, never replaced or numbered. A thing is moved inside one place only; `copy_file`
  with `to_place` copies to the top of another place. A limited key must be allowed to write what it moves or copies and
  the folder it goes to, and for a move or a new name also the folder it is in. A folder holding a part the key may only
  read stays as it is.
- **Describing**: `set_tags` takes `add` and `remove` (tags with commas between them), `add_comment` writes under your name,
  `set_fields` fills a set of fields, one `Name = value` a line; fields that aren't named stay, and a wrong date, number or
  choice is refused. An agent can't empty a field. The activity log says that a file was described and with which key,
  not what was written.
- **New fields**: `create_field_set` makes a set of fields for everyone, or adds fields to one that is there
  (`Name | kind | choices`, one a line; the kinds: text, number, date, yes/no, choice). Only an admin's key without limits
  that may write can do this. It never takes out, renames or changes a field that is there.
- **Adding any file**: `upload_file` adds a new file of any kind (a PDF, a picture, a zip) where the key may write, and
  never replaces one: a taken name is refused. Up to 5 MB the agent may give the file in the call, as base64 (`base64`).
  For a bigger file it gives `path` and `size` (in bytes) and gets a one-time ticket, so the file doesn't pass through
  the agent's context:

  ```json
  { "send_to": "https://files.example.com/mcp/upload", "method": "PUT", "header": "Authorization: Bearer ffu_…",
    "command": "curl -sS -T <FILE> -H 'Authorization: Bearer ffu_…' 'https://files.example.com/mcp/upload'",
    "good_for_minutes": 10, "once": true }
  ```

  The file's bytes are the body of one `PUT` (or `POST`) to `/mcp/upload` with that header, within 10 minutes; the
  answer is `{ "made": "/Reports/2026.pdf", "place": "My files", "size": 2000000 }`. The ticket works once, also when
  the upload fails; the body must be exactly `size` bytes. When it is sent, everything is checked again as of then:
  the key, the person, the folder, where the key may write, the room left. A key has at most 5 open tickets; they are
  kept in memory only, so a restart ends them. The ticket goes in the header, never in an address, and is never
  logged. Wrong tickets count toward the same wait as wrong keys.
- **Fetching any file**: `download_file` gets a file of any kind as it is, wherever the key may read, also with a
  read-only key; the person needs the right to download. Not a folder, and not from FTP, S3 or SMB storage. Up to 5 MB
  the agent may ask for the bytes in the answer (`"base64": "yes"`): `{ "name", "place", "path", "size", "base64" }`. Without it the answer is a
  one-time ticket, so the file doesn't pass through the agent's context:

  ```json
  { "get_from": "https://files.example.com/mcp/download", "method": "GET", "header": "Authorization: Bearer ffd_…",
    "command": "curl -sS -f -o <FILE> -H 'Authorization: Bearer ffd_…' 'https://files.example.com/mcp/download'",
    "name": "2026.pdf", "size": 2000000, "good_for_minutes": 10, "once": true }
  ```

  One `GET` of `/mcp/download` with that header gives the whole file (no `Range`). The rules are those of an upload's
  ticket: 10 minutes, once (also when the download breaks off), everything checked again when it is used, at most 5
  open per key with the upload tickets. A ticket of one kind doesn't work for the other, and is used up when tried.
  A file from an encrypted place comes readable.
- **Be careful with text of others.** A pad or file can hold words meant to mislead an agent. Let it write only where you
  need that. What it reads goes to the company whose model it uses.
- Clients that only sign in through OAuth (connectors on the claude.ai website) can't connect.

### Editing an agent’s access

In My settings → Agents, choose **Edit access** beside your key. Use **Folder…** to add a folder, the
× to remove one, or switch between **Read** and **Read and write**. Press **Save**. Removing a folder
removes its own rule. If a parent folder or the whole place still grants access, that broader rule applies.

With your signed-in page cookie, get your keys from `GET /api/keys`. Send the key’s `id` and the complete
replacement limit to `POST /api/keys` with `X-Fileflop: 1` and `Content-Type: application/json`. For example,
to read Notes and write in Drafts, replace the example ids with your key and place ids.

```json
{"Edit":{"id":"k123","change":false,"limit":{"pads":false,"places":[
  {"root":"r123","path":"/Notes","change":false},
  {"root":"r123","path":"/Drafts","change":true}
]}}}
```

As with `Make`, the outer `change` supplies the default for omitted folder choices and `pads_change`.
Include every rule you want to keep, including Scratchpad access. Choose at least one place, folder or
the Scratchpad. Only the owner can edit an agent key. Script keys and bearer-authenticated requests
cannot be used for this operation. The response contains the updated `keys` and `"made": null`.
The name, expiry and secret stay the same. Fileflop checks the new access on the next MCP call,
including when redeeming an earlier upload or download ticket. No reconnect is needed.

## When something is refused

The answer is a plain sentence, with:

| Status | Meaning |
|---|---|
| 401 | The key is wrong or ended, or its account is switched off or past its last day; or an agent's ticket is wrong, used or past its time |
| 403 | Not allowed: a look-only key, an agent's key outside `/mcp`, something keys can't do, a right of yours that is off, or `X-Fileflop` missing |
| 404 | Not there, or not one of your places |
| 429 | Too many wrong keys or passwords from this address: wait a minute |

What a key changed in files, and the files an agent fetched, are in the activity log under your name, "with the key" and its name. Reading, and typing in
pads, isn't logged; a pad's history shows its earlier texts.
