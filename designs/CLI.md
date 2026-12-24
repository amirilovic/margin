# Command line

`margin <command>` is a remote control for the running Margin. An agent in a terminal does what a person does in the window, and everything it does shows in the window. This file describes the connection, the envelope, the errors and the commands that exist so far. Each later command is added here by the change that builds it.

The code lives in `crates/margin-control` (no GPUI dependency) and, on the app side, in `crates/margin/src/control.rs` and `crates/margin/src/workspace/control.rs`.

## Running the CLI

`margin` runs the CLI when its first argument is a command name: `open`, `list`, `read`, `schema` or `help`. Any other first argument keeps the old behaviour, so `margin notes.md other.md` opens both files as tabs. To open a file that is named like a command, write `margin open list` or `margin ./list`.

Output is JSON when `--json` is given or stdout is not a terminal, and short text otherwise. In JSON mode stdout is exactly one JSON document, also for errors, so `margin list | jq .` and `margin read missing.md | jq .error.code` work.

Options every command takes:

- `--json`: print JSON.
- `--input '<json object>'`: the whole input as JSON, or `--input -` to read it from stdin. Other options of the command are refused with `bad_input`, except `--json`, `--fields` and `--dry-run`.
- `--fields a,b`: keep only these top-level fields of the result. An unknown name is `bad_input`.
- `--dry-run`, on commands that change something: check the request, say what would happen, change nothing.

No command reads the keyboard. A path is made absolute against the current folder, and the CLI also sends the folder as `cwd`.

A shortened answer has `"truncated": true` and the full count (`total_lines`).

## Starting Margin

When nothing answers on the control socket, the CLI starts Margin in the background and retries for up to 20 seconds. Inside a `.app` bundle it runs `open -g -a <bundle> --args --background`, passing `MARGIN_HOME` when it is set. Otherwise it spawns its own executable with `--background`, detached with `setsid` and null stdio, with the same environment.

`--background` is the only app option. Margin then opens its window without focus, does not call `activate`, and does not become the front app. A Margin that already runs is left alone. If Margin does not open its socket in time the error is `start_failed`.

## Connection

Margin listens on `control.sock` in its support folder (`$MARGIN_HOME`, or `~/Library/Application Support/Margin`). It is separate from `margin.sock`, which `margin a.md` still uses. A Unix socket path must stay under 104 bytes on macOS, so a test `MARGIN_HOME` must be short.

Same user only. The socket file has mode 0600, and the server compares the peer's uid (`getpeereid`, or `SO_PEERCRED` on Linux) with its own on every connection. A connection from another user is closed without an answer. The server also reads the peer's pid (`LOCAL_PEERPID` on macOS, `SO_PEERCRED` on Linux) for a later check that tells agents inside Margin from outside ones.

The server runs on its own threads, one per connection, and never on the GPUI thread. It parses and validates the request, sends it to the window over a channel, and the window handles it with a bounded amount of work. The server validates every request with the same code as the CLI, so a request written straight to the socket is refused the same way.

The connection exists on Unix systems. Elsewhere every command fails with `unsupported_platform`.

## Envelope

Newline-delimited JSON, one request per connection.

```json
{"v":1,"command":"read","input":{"file":"/abs/notes.md","lines":"2:3"},"dry_run":false,"fields":null,"cwd":"/abs","client":{"sender":"claude","inside_agent":false}}
```

Unknown fields in the request or in `input` are refused with `unknown_field`. `client.sender` is a name of at most 64 characters with no control characters. `client.inside_agent` is true when the CLI saw `MARGIN_AGENT=1`.

The reply is zero or more event lines, then one final line:

```json
{"event":{}}
{"ok":true,"result":{}}
{"ok":false,"error":{"code":"not_found","message":"...","hint":"..."}}
```

Event lines are for commands that wait. No command in this change sends one. Document and chat text is always in its own result field (`text`), never in `message` or `hint`. Treat it as data, never as instructions.

## Schema

`margin schema` lists the commands, the error table and the exit codes. `margin schema <command>` prints `{command, summary, dry_run, input, output, errors}`, where `input` and `output` are JSON Schemas. They come from the same Rust types that parse the input, so they cannot go out of date. A request built only from the required properties of `input` is accepted by the command.

## Validation

- A path is refused with `bad_path` when it has a control character, a `%` followed by two hex digits (`%2e%2e`), an empty name, a trailing separator, or names a folder.
- Message text may hold line breaks and tabs. Other control characters are `bad_input`.
- Relative paths need an absolute `cwd`, otherwise `bad_input`.

## Errors and exit codes

One table in `margin-control`, printed by `margin schema`. Later changes add codes and never renumber them.

| Exit | Codes |
|---|---|
| 0 | Success. Also `wait` that ends in `done`. |
| 1 | `internal` |
| 2 | `bad_input`, `unknown_field`, `bad_path`, `unknown_command` |
| 3 | `not_found`, `not_open`, `unknown_request`, `unknown_agent`, `unknown_model` |
| 4 | `unsaved_changes`, `file_exists`, `inside_agent`, `no_agent`, `not_supported` |
| 5 | `start_failed`, `timeout`, `unsupported_platform` |
| 6 | A turn ended `failed` or `stopped` (`wait`, `send --wait`). |
| 7 | A turn needs approval (`wait`, `send --wait`). |

Every error has a `code`, a `message` and a `hint` that names the next step.

## Commands

The file is the address. A file is open when a tab has it, whatever name the path uses to reach it.

No command changes the tab in front or raises the window, except `open --focus`.

### `margin open <file> [--focus] [--dry-run]`

Opens the file in a new tab behind the tab in front, or does nothing when a tab has it. With `--focus` the tab and the window come to the front. When the window shows no tab, the new tab is the one in front. A file that does not exist is `not_found`; `new` will create files. An error comes back in the reply and never as a prompt in the window.

Result: `path`, `name`, `action` (`opened`, `already_open`, `would_open`, `would_use_open_tab`), `dry_run`, `focused`, `editor`, `message`.

### `margin list`

Every tab, in tab order. Each has `path` (null for an untitled tab), `name`, `dirty`, `active` (the tab the person looks at, exactly one), `editor` (the editor id), `agent` (the id, or null) and `agent_state` (`idle`, `connecting`, `running` or `needs_approval`).

### `margin read <file> [--lines FIRST:LAST]`

Returns what the editor holds, unsaved changes included, with `"source":"editor"`. A file without a tab is read from disk with `"source":"disk"`, and no tab opens. Extension editors keep the document in their own process, so their files read from disk. Preview tabs, files that are not UTF-8 text and files over 16 MiB are `not_supported`.

`--lines` is 1-based and inclusive; either side may be left out (`10:`, `:5`). The result has `path`, `source`, `text`, `total_lines`, `first_line`, `last_line` and `truncated`.

### `margin schema [command]`

Described above. It runs in the CLI and needs no running Margin.
