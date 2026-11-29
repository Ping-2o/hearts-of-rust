# rewritten-hoi4 / hoi4tools

A **Rust** editor for Hearts of Iron IV career profiles (`.pr`) and save games
(`.hoi4`, including ironman), plus plain Clausewitz text files (mods, `HOI4txt`
saves). Rust port of `hoi4_pr.py` / `hoi4_pr_editor.py` with byte-perfect
round-trip guarantees and surgical edits.

```
cargo build --release
./target/release/hoi4tools <file> <command>   # CLI
./target/release/hoi4gui                      # GUI
```

## GUI (hoi4gui)

Native GUI (egui) for browsing and editing profiles and saves:

* **Lazy tree** — millions of nodes render on demand; huge child lists are
  paginated ("show more" per container)
* **Inspector** — click any scalar to edit it; `Apply` writes the change into
  the in-memory document (fixed-width scalars are edited in place with zero
  re-parse; strings trigger a structure-preserving re-parse)
* **Path bar** — type a path (`countries."AUS".preferred_tactic`) and hit
  `Go`; the tree expands to it
* **Find** — substring search over key names (resolvable result paths);
  click a result to jump
* **Open / drag & drop** any `.hoi4` / `.pr` / text file
* **Save / Save as…** with `.bak` backup; **Verify** re-encodes the
  in-memory state and checks byte-perfection; **Reload** (asks before
  discarding unsaved changes)

## Performance

A 70 MB ironman save parses in ~110 ms (8.5 million nodes) and re-encodes
**byte-for-byte identical**. A `set` edit changes exactly the target value's
bytes and nothing else (typically 1–8 bytes in a 70 MB file).

## Commands

| command | description |
|---|---|
| `verify` | parse + re-encode; proves the parse is byte-perfect |
| `show [PATH] [--depth N]` | render a subtree (default depth 6) |
| `list [PATH]` | one level of a container |
| `get PATH` | print the value at a path |
| `set PATH VALUE [--out F] [--no-backup]` | typed, width-preserving edit |
| `find QUERY [--limit N]` | search key names; prints resolvable paths |
| `export json\|csv [--out F] [--depth N]` | dump the document |
| `stats` | node/container counts |

`set` writes a `.bak` backup next to the file by default and refuses to write
if the edit would break parsing (it re-parses the result before saving).

## Path grammar

```
name            object member key (token name; 0x#### also accepted)
name[i]         i-th child of the member `name`      (hoi4_pr_editor parity)
name#[i]        i-th occurrence of member `name`      (new)
[i]             i-th bare array element
name[tag=GER]   member `name`'s child record with tag == "GER"
"GER"           string-keyed member (quoted segment; quotes optional)
```

Segments are joined with `.`. Example:

```
hoi4tools save.hoi4 get 'countries."AUS".preferred_tactic'
hoi4tools save.hoi4 set 'countries."AUS".preferred_tactic' 99
```

## Formats & the two discovered grammar quirks

Auto-detected: `HOI4bin` → binary save, `HOI4txt` → text save, else binary
profile (`.pr`), falling back to Clausewitz text (mod files).

The binary grammar is jomini lexemes (`[key u16][EQUAL][value]`…) with two
quirks that the reference Python tools did not know, both **discovered and
verified empirically** against five 39–70 MB ironman saves:

1. **String keys.** Members can be keyed by strings: `"GER" = { … }`,
   `"0" = { … }` (history queue entries). Encoded as
   `[QUOTED/UNQUOTED][len u16][bytes][EQUAL][value]`. The critical case is a
   **length-1** string key: its length prefix (`0x0001`) is byte-identical to
   `EQUAL`, so a parser must read the whole string token *before* looking for
   `=`. Misreading this desyncs the stream.

2. **F32 has a 6-byte payload.** Lexeme `0x000D` in saves is `[i32 (value *
   1000)][u16 tail]` — not a plain 4-byte i32. The 2 tail bytes frequently
   look like structural tokens (`03 00` = OPEN); treating them as structure
   creates phantom containers and eats the country records' closing braces.
   The tail is preserved verbatim by the serializer and untouched by `set`
   (edits splice only the i32 part). `F64` (`0x0167`) was tested and is a
   plain 8-byte payload.

With both handled, all five saves parse to a perfectly balanced EOF and
round-trip byte-perfect.

## Layout

```
src/model.rs    node arena (DFS order + sibling links), value decoding
src/binary.rs   binary parser, byte-perfect serializer, value encoders
src/text.rs     HOI4txt / mod-file parser
src/path.rs     path resolution
src/render.rs   show/list/find/export
src/main.rs     CLI
tokens/         embedded 10,772-entry lexeme token table
tests/          round-trip tests incl. string-key and 6-byte-F32 regressions
```

## The arena model

Nodes are stored DFS-ordered in one flat `Vec<Node>`; each node keeps the byte
span of its value and children are a singly-linked sibling chain (`kid0` +
`next`). Children are *not* contiguous in the arena (a container's
descendants interleave with its siblings' subtrees), which is why the naive
`kid0..kid0+nkids` range model fails — see the sibling-link design.

`set` performs a payload-level splice for fixed-width scalars (preserving the
lexeme id and the F32 tail) and a whole-token splice for strings/tokens;
everything else in the file stays byte-identical.

## Engine & game data (`HOI4_DIR`)

**No Paradox assets are included in this repository.** No Hearts of Iron IV
game data, saves, profiles, binaries, or proprietary tables are distributed
here; you must provide your own local installation of Hearts of Iron IV.

Set `HOI4_DIR` to your Hearts of Iron IV game directory (the folder containing
`common/` and `map/` — on macOS Steam installs this is typically
`~/Library/Application Support/Steam/steamapps/common/Hearts of Iron IV/hoi4.app/Contents/Game`):

```sh
export HOI4_DIR="/path/to/Hearts of Iron IV"

# Launch the wgpu Clausewitz shell (auto-detects default Steam paths if HOI4_DIR is unset)
cargo run -p cw-gui --release

# Run the standalone data loader census
cargo run -p cw-engine --release

# Run the test suite (tests requiring game data skip cleanly when HOI4_DIR is unset)
cargo test
```
