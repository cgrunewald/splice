# Writing a plugin

A plugin teaches Splice a kind of media it makes itself: a document, how it
renders, and its place in the window. Scores, scenes and symbols are plugins,
and nothing in the rest of the editor knows them by name.

Plugins are Rust, built in: nothing is loaded while Splice runs. Implement
`Plugin` (`crates/splice-app/src/editor/plugin.rs`, where every hook is
described), and either keep it in a repository of its own or add it to Splice.

## In a repository of its own

Splice's editor is a library, `splice_app`. A plugin's crate depends on it, and
its program is Splice with the plugin in it:

```toml
[dependencies]
splice-app = { git = "https://github.com/cgrunewald/splice", rev = "…" }
splice-core = { git = "https://github.com/cgrunewald/splice", rev = "…" }
```

```rust
fn main() {
    splice_app::run(&[&my_plugin::MyPlugin]);
}
```

- `splice_app::api` is everything a plugin builds on. It changes as the editor
  does, so name one commit of Splice, and move on when you choose to.
- Name the program `splice`, and it is installed in place of the one without:
  `splice ctl` and the desktop find it.
- Another crate cannot add methods to `Editor`: put yours in a trait of your
  own, implemented for it.
- To have several plugins, list them all in `run`.

## In Splice

1. Put it in `crates/splice-app/src/editor/plugins/`, and list it in `PLUGINS`
   in `plugin.rs`.
2. Keep what has no need of a window (the format, its checks, its timing) in
   `crates/splice-core`, with tests.

## What it must say

| | |
|---|---|
| `id` | names it in projects and in `splice ctl`; never change it |
| `name`, `glyph` | what one of its documents is called, and its icon: one in `icons.rs`, or its own from `icons` |
| `engine` | names the renderer; change it when the same document would look different |
| `output` | what it renders to: picture or sound, its container and size |
| `render` | writes that file. It runs off the UI thread, may take its time, may run another program, and reports `progress` |

Its document goes in a `Recipe::Plugin(Made { plugin, source, duration, … })`,
where `source` is any text. `Editor::add_recipe` puts one in the project, and
`edit(cx, |p| p.set_recipe(id, recipe))` changes one: that is an undo step, and
the render, the cache and the clips' lengths follow.

## What it may take over

| Part of the window | Hooks |
|---|---|
| **Its own timeline**, in place of the viewer and inspector | `workbench`, with `bench` for what it keeps while open; `delete`, `escape`, `unselect`. `Editor::hold` drags something |
| **The main timeline** | `marks`, along the foot of its clips; `retimes` |
| **The asset library** | `shelf`, `render_shelf`, `shelf_opened`, `shelf_action`; `make` and `create` for a "New…" tile; `listed` |
| **Properties** | `inspect`, sections at the top of the inspector |
| **Formats** | `formats` and `import` for files dropped in; `file` and `rewrite` for a document edited in a text editor |
| **Scripting** | `scripted`, `helps` and `ctl` for `splice ctl <id> …`, with `usage`, `options` and `switches` for its command line; `still` for `splice --still`; `commands` and `run` for the command menu; `how` tells an assistant what is open |

`Editor::kept` remembers things for as long as the window is open, and
`Editor::prompt` asks for a line of words.

## Having things made elsewhere

A document can want things a service makes: a script wants its lines spoken by
ElevenLabs. The plugin says what, and what to do with it. Splice does the rest.

| | |
|---|---|
| `wants` | a list of `Order`s: a service, a request in its terms, and a key that changes when the request does |
| `receive` | puts the `Goods` (a file's hash, and a note on it) in the document, and names them in `Made::files` |
| `undecided`, `decide` | when something must be chosen first from what the service offers (a voice each) |
| `owed` | how much that comes to, shown before anyone pays for it |

Then `Editor::gather(id, …)` finds the key (asking the person if there is
none), fills the orders in turn, and puts everything in as one undo step. An
order filled before is not made or paid for again. If something goes wrong or
the person stops it, what was made by then is used, and the rest is still
wanted. `Editor::gather_bar` is a button with its cost, progress and Stop;
`splice ctl gather --media M` works for every plugin.

In `render`, a file is at `services::find(hash)` (`api::made_file`), or in the project at
`job.store`: it is copied there and kept as long as a version uses it.

**To add a service**, implement `Service` (`editor/services.rs`): its key, its
`offers`, and `make`, which fills one order into a file. List it in `SERVICES`,
and any plugin can order from it. `eleven.rs` is the example.

## Secrets

A service names its key as a `Secret`. A plugin that needs another lists it in
`secrets`, reads it with `Editor::secret`, and asks for it with
`Editor::ask_secret`. Splice keeps it in the system's keychain (Keychain, or
the Secret Service on Linux). Where there is none, it lasts until Splice
closes, or comes from the environment variable the `Secret` names.

- Never put a key in a document, a file, an error or a `splice ctl` answer.
  `Key` does not print, on purpose.
- Give it to another program on its standard input, not as an argument.
- Send it over https only, and do not follow redirects with it.

This keeps keys out of projects and transcripts. It is not a wall between
plugins: they are all part of Splice, and could read each other's.

## Running another program

A renderer can be a program. One for Blender, say, would keep the path of a
`.blend` file and the frames wanted as its `source`, read `.blend` files with
`formats` and `import`, and in `render` run
`blender --background FILE --python …`, reading its output to report progress,
then encode the frames to `job.out`. When the program is missing, return an
error that says how to get it: it shows on the media and in its editor. The
document should hold a hash of the file as well as its path, so a changed file
renders again.

## Where the plugin is missing

A project keeps the last render beside each document (unless `embeds` says
not to), so it opens, plays and exports in a Splice without the plugin. Only
editing needs it.

`plugins/scene.rs` is the smallest whole example.
