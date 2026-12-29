# Changelog

## 0.10.16 — 2026-12-29

### Added
- **`layout`, a bundled plugin that arranges a tab's panes.** `:layout main-left` re-tiles the panes you already have as one of five presets: `even-horizontal`, `even-vertical`, `main-left`, `main-top` and `grid`. Nothing opens or closes, and every pane keeps its buffer, cursor and scroll. `<C-w><Space>` (or `:layout-next`, and `:layout-prev` back) steps the tab through `layout.cycle`, and says which layout it landed on. `layout.main-size` (default `60%`, or a number of cells) sets the main pane's share. Layout files say what each pane shows (a file, an open buffer, or a command such as `Tree` or `terminal cargo watch`): write `~/.config/lattice/layouts/<name>.toml`, or `.lattice/layouts/<name>.toml` in a project, and `:layout <name>` arranges the tab as it says; `:layout-tab <name>` opens it in new tabs, and a bare `:layout` or `:layout-tab` opens a picker over every layout with its description. A project's command panes wait instead of running, since a project's files can come from a repository you cloned: each shows the command it holds, and `<CR>` in it runs the command there. `:layout-save <name>` saves the current tab as a layout of yours, `:layout-save-project <name>` into the project (add `!` to replace one), and `:layout-delete <name>` deletes one after asking. A `rules.toml` beside your layouts, or in a project's `.lattice/layouts`, says where the editor puts what it opens itself: the file tree pinned at the left, `*compilation*` along the bottom without taking focus, one plugin's output in a tab. A project's rules come first and place only what opens in that project. The files are read again whenever they change, a file that does not read is refused with its line while the rules before stay, and `:layout-rules` lists the rules in force. `:layout-undo` puts the tab's panes back as they were before its last change, whether a layout, a split, a close or a resize, and `:layout-redo` takes it again. A pane closed since comes back showing what it showed, if that buffer is still open. Each tab remembers `layout.history-size` arrangements (default 50). Turn it off with `:set layout.enabled=false`. See [layout](help:layout).
- **A plugin can ask for one directory in every project: `fs:read:{project}/<dir>` and `fs:write:{project}/<dir>`.** The grant reaches that directory inside whichever project a file is in (`.lattice/layouts`, say) and nothing else there: not the project's sources, not `.lattice/llm.toml`. It is checked each time the plugin reads, writes, lists or watches a path, after following symlinks, so a link out of the directory is refused and so is a file in no project. `:plugins` shows where it reaches in the project you are in, and a refusal names the grant. See [Capabilities and your configuration](help:plugins#capabilities-and-your-configuration).

### Changed
- **Breaking for plugins: `display-buffer` says where with a `placement`, and names its `source`.** `display-target` (`split`, `vsplit`, `tab`) is replaced by `placement`, which adds `active-pane` and `side` (a pane along an edge of the tab, with an optional size). The payload's `source` field is renamed `content`, and a new `source` names what kind of output it is (`org.export`, say), so a placement rule can send one plugin's output somewhere of its own; left unset, it is the shared `plugin` source. Plugins also gain `apply-layout`, an effect that arranges a tab's panes, or new tabs, in one step, a `layout-changed` event when a tab's panes change shape or size or show other buffers, `layout.snapshot` to read every tab's panes and what each shows (a layout pane can also show a named buffer of the plugin's own, as `display-buffer` can), and `set-placement-rules` to publish placement rules of their own, which go when the plugin unloads; a project's rules are published for the project's root and place only what opens in that project. A plugin may now name a command by its alias (`terminal`, `Tree`) wherever it names one, and may open the file tree, oil, `*messages*`, help, the LSP and AI logs and a plain terminal by command; `terminal` with a command to run needs the `proc:spawn` capability. A manifest can grant one directory in your lattice config directory with `fs:read:{config}/<dir>`, wherever `$XDG_CONFIG_HOME` puts it, and `host-services.config-dir` says where that is; `host-services.list-dir` lists one directory's own files, dotfiles and linked files included, without the picker's ignore rules, and `host-services.make-dir` makes a directory within a plugin's writable paths. `host-services.defer` hands work from a command to the plugin's own event handler (`event.deferred`), for what must not hold up a keystroke, such as writing a file; no other plugin sees it or can send one, and the handler's first post may finish the command in the tab you are in, as the command could have, provided the tab has not changed since. These ship in plugin API 0.12.0 (`lattice:plugin-host@0.12.0`): a plugin built for 0.11 is rebuilt against `lattice-wit = "0.12"`.
- **Breaking: the ten `*.display` options are gone; placement rules say where output opens.** `lsp.status.display`, `help.topic.display`, `help.describe.display`, `help.apropos.display`, `help.list.display`, `hover.display`, `signature.display` and `picker.result.display` are replaced by a placement rule matching that output's `source` (`lsp.status`, `help.topic`, `help.describe`, `help.apropos`, `help.list`, `hover`, `signature`, `picker.result`). A rule can also put it in a side pane or a tab, which no option could. `lsp.log.display` and `messages.display` are gone too: they had no effect, since `:lsp-log` and `:messages` open in the current pane. None of the ten exists any more, so remove them from `lattice.toml`; [layout](help:layout) lists every source a rule in `layouts/rules.toml` can match. One thing the options could do is gone: a rule names panes and tabs, so it cannot choose between a centred and a floating popup. Out of the box nothing moves. Signature help and the `gl` line-diagnostics popup no longer share hover's setting: each has a source of its own (`signature`, `diagnostics.line`).
- **Placement rules also place `:messages`, `:lsp-log`, `:lsp-trace-log`, `:ai-log`, `:compile`, `:!cmd`, `:Tree`, `:terminal` and the buffers modes open by name (magit's views, `*plugins*`, a plugin's buffers).** Each opens in the current pane, as before, until a rule matches it (by `source`, `major` or `name`). A rule can also set `reuse`, so repeated opens share one pane rather than stacking new ones. Opens you aim at a pane are never moved: `:e`, `:b`, `gf`, jumps, a picker's `<C-s>`/`<C-v>`/`<C-t>`, `:tabterminal`. A rule's path glob now reads as a `.gitignore` line does: `*_test.go` matches a file name anywhere and `src/*.rs` the end of a path, where before only a glob written from the root matched.
- **A view that takes a moment to build says it is loading.** `C-x g` on a large repository, and the other magit views, used to show a blank buffer until their content arrived. Past a short grace (150 ms, so a quick view does not flash), the buffer shows `loading <name>…` along its top, and the view's own headerline takes that row the moment it has something to say, so nothing below it moves. Any built-in view that builds its content as it opens gets this, with nothing for the view to do. Views from plugins do not have it yet.
- **A file that is slow to read no longer holds up the editor.** The file is read off the editor's thread. An open that takes longer than a frame (a large file, a network mount, a cold disk) shows the file's buffer at once, empty and read-only, with `loading <file>…` along its top, and fills it when the read lands, without a key pressed. You can keep working, or open something else, meanwhile; the read lands in its own buffer wherever that is. A jump into a file still loading (go to definition, a picker's match, a link, `gf` to `file:12`) lands where it was asked once the text arrives, in every pane still showing the file; a pane you have taken elsewhere is left alone. A layout reads all its files at once, so a layout of slow files is up as soon as one would be. Until the read lands, nothing writes the buffer: `:w`, `:w <path>` and `:wa` refuse it, and a language server's rename that reaches the file skips it and says so, since writing the empty text would overwrite the file. A read that fails leaves the buffer that way, its headerline saying why. Opening or reloading a file that is still loading reads nothing more. `:e!` reads the file again into the buffer it is in, off the editor's thread too: it keeps its cursor and modes, and a slow re-read leaves the earlier text showing, read-only, until the new text lands. Autoread reads a file that changed on disk off the editor's thread as well, and you can keep typing while it does. Opens that land within the frame look as they always did.
- **`<C-w>=` sizes panes as vim does when splits are mixed.** It gave every pane an equal area, so with a pane beside a column of two, the lone pane got a third of the width. It now makes panes equal width across each row of columns and equal height down each column of rows, so the lone pane gets half, and the two in the column split it evenly. Panes split one way only are equal as before.

### Fixed
- **A file changed just after you opened it is reloaded too.** Autoread starts watching a file a moment after reading it, and a change in that moment was never noticed. Each file is now checked once when its watch starts.
- **Deleting a file you opened through a symlinked folder is reported.** The "no longer available on disk (buffer kept)" warning never came for one, on macOS for anything under `/tmp`, so nothing said the buffer held the only copy.
- **A picture or PDF opened through a symlinked folder keeps its name when it changes on disk.** The reload used the path the file watcher reports, which has links resolved, so the buffer was renamed to the real location (on macOS, `/tmp/…` became `/private/tmp/…`). Every reload, warning and conflict diff now uses the path you opened the file by.
- **`<CR>` in a tutor lesson no longer leaves the lesson.** Away from the lesson card it jumped out of the section you were playing into the lesson's raw text. It now does nothing there, as in any buffer, and still opens the next lesson from the card.
- **Another plugin asks lighthouse for a language server through its commands.** Lighthouse's commands handed their work to its event handler over a plugin event any plugin could send, with any server name in it, past the check the command makes. That request is now addressed to lighthouse alone. A plugin that wants a server installed, updated or removed names `lsp-install`, `lsp-update`, `lsp-update-all` or `lsp-uninstall`, which lighthouse now exports, and the name is checked as yours is.
- **A plugin's confirm that carried one argument ran its `y` command without it.** A confirm passes the arguments for its `y` command along, but only as a list: a single plain value was dropped on the way, so the command ran as if given nothing. It now arrives as the command's first argument. Values the command does not take are still left out, and now logged.
- **`:plugins` shows a plugin quarantined whichever part of it crashed.** A plugin that crashed in anything but the first part to load (a picker, its event handlers, its modes) stayed `healthy` in `:plugins` while every command it offered answered "plugin quarantined". An open `:plugins` view could also miss a crash it was shown during, until something else refreshed it.
- **A plugin's folder that does not exist yet, under a linked directory, is still its own.** With `~/.config` linked into a dotfiles checkout (or on macOS, where `/var` is a link), a plugin listing or searching a folder it was granted that had not been made yet was refused as outside its paths. It now finds the folder empty.
- **A plugin could write outside its folders through a broken symlink.** A link inside a plugin's writable folder that pointed at a file that did not exist yet passed the check, and saving through it created that file wherever the link pointed. Such writes are now refused, as reads already were.
- **A plugin's confirm dialog could run a closed command when you answered no.** The command for `y` was checked against what the plugin may run, but the one for `n` was not, so declining could run a command no plugin may name, such as `shell-command`. Both answers are now checked.
- **Opening a buffer completes as the command runs, not after it.** `:e`, `:messages`, `:Tree`, `:help`, `:lsp-log`, `:ai-log`, `:tutor` and the opens behind pickers and links used to finish in the window once the command had returned, in whichever pane had focus by then. A command or plugin that opened a buffer and then acted on it in the same step acted on the buffer it started in. Now the open happens in order, in the pane focused at that moment, which is also what lets each command pane of a layout show its own buffer.
- **One `<C-w>>`, `<C-w><`, `<C-w>+` or `<C-w>-` moves one border.** In three or more columns (or rows), resizing a pane also moved the border of every split around it of the same kind, so one press could widen a pane twice over and shift a pane you were not resizing. It now moves only the border nearest the pane.

## 0.10.15 — 2026-12-18

### Added
- **`:llm-complete`: the language model suggests the text at the cursor.** `<C-x><C-a>` in Insert mode, or `:llm-complete` from Normal, asks the model, and its answer shows as ghost text: `<Tab>` or `<C-y>` takes it, `<C-Right>` takes a word, `<C-e>` drops it, and typing on cancels the request. Only the text around the cursor in the current buffer is sent, at most `llm.complete.context_bytes` (8 KiB) of it, with no chat, context, tools or system prompt of yours, and `llm.exclude` still refuses a file. A code fence, a line started over and text already after the cursor are trimmed from the answer. In the middle of a line the suggestion is drawn at the cursor and the rest of the line moves right while it shows, in the window as in the terminal. Set `llm.complete.model` to a small, fast model; unset, it uses `llm.model`. Give an OpenAI-compatible provider a `fim_url` (Mistral's Codestral, DeepSeek's beta endpoint, or Ollama's `/v1/completions`) and completions send a fill-in-the-middle request there, the text before and after the cursor and nothing else; the guide has the three set up. These endpoints were tried against recorded responses, not live servers. `:set llm.complete.auto` asks by itself once typing pauses for `llm.complete.delay` (75 ms, as Copilot waits in other editors), in a file, when the rest of the line is nothing or only closing brackets and quotes with at most one `:`, `{`, `;` or `,` after them; it is off by default since it sends code without a key being pressed, and an automatic request that fails says nothing. See [`llm-mode`](help:llm-mode).
- **A typed snippet trigger shows what it expands to.** Once a whole trigger is typed at the end of a line, the snippet's body shows dimmed after the cursor, its further lines as rows below, and `<Tab>` or `<C-y>` expands it with live placeholders; typing on leaves the word as typed. In the completion popup a selected snippet row previews its body the same way, on one line. `snippet.ghost_text` is `code` by default, which leaves out markdown, org, plain text and other prose; set it to `all` or `off`. See [`snippet-completion-mode`](help:snippet-completion-mode).
- **`:tutor` carries on where you left off.** In this session or a later one it reopens the lesson you were on at the section you were reading and the exercise you were on, with your diamonds, score and edits to the lesson; after a finished lesson it opens the next. `:tutor N` still starts lesson N afresh, and `lattice --tutor` with no lesson resumes too. If an update changed the lesson, it resumes at the same exercise on the new text and says so. Where you are is kept in `tutor-progress.toml` in your config dir, noted each time an exercise ends or you turn a section. See [`tutor-mode`](help:tutor-mode).

### Changed
- **The completion popup's preview follows the row you select.** With `completion.ghost_text` on it previewed the top candidate whichever row was selected; it now previews the selected one, and `completion.ghost_text` set for one buffer or language is honoured there.
- **A suggestion of several lines shows in full.** Its first line is drawn after the cursor and the rest as dimmed rows below it, moving the lines under it down, as other editors do; typing a matching line break turns the next row into that line in the same frame, so the text below does not jump. A suggested line wider than the window is cut off at its edge. See [`inline-suggestion-mode`](help:inline-suggestion-mode).
- **The completion popup's preview at the cursor follows your theme.** With `completion.ghost_text` on, the rest of the top candidate was drawn in a fixed grey in the terminal and the inlay colour in the window; both now use the theme's new `ghost.text` element, italic by default, which every suggestion drawn at the cursor will share. See [`inline-suggestion-mode`](help:inline-suggestion-mode).
- **The tutor's headerline follows your theme.** It takes its colours from the colorscheme instead of its own navy and neon, and `:colorscheme` repaints it. A theme can set them as `tutor.headerline` (the background) and `tutor.headerline.<part>`. The score is drawn in diamonds, `◆` and `◇`, in place of stars. Clearing a lesson now flashes the whole headerline through the theme's bright colours for about three seconds, where the old twinkle was easy to miss; it changes colour under three times a second, slow enough to be safe for photosensitive readers. See [`tutor-mode`](help:tutor-mode).

### Fixed
- **`:tutor N` on a lesson you have edited puts back its text exactly.** Each restart left a blank line at the end of the lesson, one more every time.

## 0.10.14 — 2026-12-16

### Added
- **The tutor celebrates.** A finished lesson's banner twinkles for a moment. Finish every lesson and fireworks go off above the lesson, settling on a banner with your total; finishing lesson 7 again with all seven done sets them off again. A lesson counts as finished once you reach its card, even by skipping. `:set notutor.animations` shows each celebration at its last frame, without motion. `:tutor-fireworks` plays the fireworks over any window, to see them without finishing the tutor. See [`tutor-mode`](help:tutor-mode).
- **Every tutor lesson is rewritten, and nearly every exercise is checked.** Each section teaches one thing and ends in one exercise; the tutor checks all of them but lesson 5's language-server bonus, so skipping is for when you want to, not when it cannot tell. Lesson 3 adds marks and the black hole register, lesson 4 the help map and events as they really are (it taught an `:autocmd` command lattice does not have), lesson 5 project search in a split, and lesson 6 is now a Rust file, so `af`, `ia`, `aa` and `aC` act on real code. Pars are what the answers take. See [`tutor-mode`](help:tutor-mode).
- **The tutor checks commands, options and splits, not only text.** An exercise can require that you ran a command, that an option is set, or that the window is split, and the tutor moves you on once it is so. One that sends you to a help page is checked when you come back. `:options`, `:set nonumber`, `:set tabstop=8` and `<C-w>v` in lessons 4, 5 and 7 are checked now. See [`tutor-mode`](help:tutor-mode).
- **The tutor shows a lesson one section at a time.** Each lesson opens on its introduction, and `<C-j>` goes to the next section once every exercise in it is done or skipped; pressed early it says how many are left. `<C-k>` goes back a section to read it again, and neither key costs a move. The lesson itself stays whole: the window is a narrow view onto it, so `:w` saves the lesson and `:widen` shows all of it, where you can keep playing. See [`tutor-mode`](help:tutor-mode).
- **Tutor exercises are scored in stars against a par.** Each checked exercise has a par, the moves its reference answer takes, shown beside its title. Within par earns three stars, beating it a bonus, within twice par two, more one; past twice par the hint appears. The headerline shows the result of each exercise as you finish it, stars so far, and on the lesson card a `NEW RECORD!` when you beat your high score. Keys a macro replays are free, so `@a` costs what it takes to type it. See [`tutor-mode`](help:tutor-mode).
- **Tables in a chat are coloured, and the prompt's can be edited.** An `:llm` chat and an `:opencode` conversation switch `table-mode` on, so a reply's tables get the table colours and a table typed into the prompt aligns with `<Tab>`. A reply's tables stay as the model wrote them: the keys do not edit the transcript. See [`table-mode`](help:table-mode).
- **Pipe tables are coloured.** Wherever `table-mode` is on, a table's borders and rule row are dim, its alignment colons are marked and its header row is bold, in every window on the buffer. Tables in code blocks are left alone. `:set notable.highlight` turns it off; a theme sets the colours as `table.border`, `table.rule`, `table.align` and `table.header`. See [`table-mode`](help:table-mode).
- **`]]` and `[[` step between a chat's turns.** In an `:llm` chat and an `:opencode` conversation they go to the next and previous turn label, take a count, and jump, so `<C-o>` comes back. Past the last turn `]]` goes to the prompt. Both chats share the keys through `conversation-turns-mode`, which they switch on. See [`llm-chat-mode`](help:llm-chat-mode).
- **A chat's turns are marked.** In an `:llm` chat and an `:opencode` conversation, each turn opens with its label, `you:` or the model's name, in a colour of its own on a band across the window, so a long chat reads as the turns it is made of. The band shows in every window on the chat, not only the focused one. A theme sets them as `chat.turn.user`, `chat.turn.assistant` and their `.band` elements. See [`llm-chat-mode`](help:llm-chat-mode).
- **Plugin API 0.11.0: a plugin mode can switch other minor modes on.** `mode-declaration` gains `implies: list<string>`, the minors that switch on with the mode and off when it goes, as a native mode's do. A name must be a registered minor or one of the plugin's own; anything else is dropped with a warning and the mode still loads. This is a new generation: every plugin is rebuilt against 0.11, and passes `implies: vec![]` where it registers a mode. Your `init.rs` needs the same if it registers modes; its `wit/` files update themselves the next time lattice builds it.

### Fixed
- **An edit in a narrow view or a search result reaches the line you see, after a line is added or removed above it.** The view kept each excerpt's old size, so once `o`, `p` or `dd` changed the number of lines in one excerpt, an edit further down went to the line one off from the one on screen, in another excerpt's file if need be. `dd` on an excerpt's last line now empties it rather than pulling up the next excerpt's first line, which its file never lost, and a line put or opened below a view's last line now reaches the file.
- **A narrow view or a search result stays in step with its edits.** After a view was re-pointed, grown with expand-context, or redrawn because its file changed elsewhere, the screen and the text the next edit went to could differ: the edit could fail to show, or bring back the view as it was before the change. Re-pointing a view at the text it already shows now also keeps its undo history.
- **`cw` changes to the end of the word, as in vim.** It also took the space after the word, as `dw` does, so `cw` on `hello world` left `world`. Now it leaves ` world`; on a word's last character it changes that character, `c2w` reaches the end of the second word, and on a blank it still reaches the next word. `cW` likewise, by WORD. `.` repeats it the same way.
- **`daC` and `ciC` work in a narrow view or a search result.** The comment objects found nothing there, since a view had no comment leader to look for. A view whose lines all come from files of one language now uses that language's; a view mixing languages still has none.
- **`u` in a narrow view or a search result undoes a whole insert.** It took back what you typed one character at a time, as no other buffer does, and a block insert (`<C-v>` then `I`) there typed its text twice on the first row.
- **Visual mode works in a narrow view or a search result.** An operator on a selection there, such as `Vjd` or `vegU`, acted on the first character of the view instead of what you had selected. Starting Visual mode could also redraw the view from the file without your last edit.
- **An edit in a narrow view or a search result lands on the line you edit.** A view left out the blank lines of the text it showed, so from the first blank line down each row was paired with a different line of the file than the one on screen, and an edit there changed that other line. A view now shows every line of its excerpt.
- **`Editor::dispatch_chord` runs operators, counts and register prefixes.** A test or plugin harness driving keys through it got `diw` as `d`, then Insert, then a typed `w`, and `3dw` without its count, because the operator's pending prefix lives in the editor and the call resolved against the caller's copy. It now resolves against the editor's own prefix and counts, as both windows do, and mirrors the prefix back into the vector you pass.
- **The tutor checks the text you practise on.** An exercise is found by its `--->` label and checks the practice text below it, so deleting or pasting lines no longer moves later exercises onto the wrong line. Lesson 1's "fix the zero" exercise can be passed now: it checked the instruction line, not `HELL0 WORLD`. Lesson 2's "delete three words" no longer counts as done before you start. In lessons 2 and 3 the practice text sits on its own line under the label. See [`tutor-mode`](help:tutor-mode).
- **The tutor moves you on when an exercise is right, and the lesson follows.** Before, `<CR>` moved the headerline to the next exercise while the cursor and the lesson stayed where they were, and pressing it too early cost a life. Now the tutor checks after every key, and once the practice text is right and you are back in Normal mode it moves on by itself, and the cursor lands on the next practice text. The headerline shows how the last exercise ended until your next key, and a lesson card at the end, where `<CR>` opens the next lesson. `<C-s>` skips an exercise. `:tutor-prev` goes back one and puts its practice text back (`u` undoes that). `<CR>` is no longer a tutor key except on the card, and `<C-j>` never skips, so a habitual press costs nothing. Lives and the speed bonus are gone; scoring is now by stars and par. See [`tutor-mode`](help:tutor-mode).
- **Tutor high scores are saved.** They never were: the file could not be written, and the error went to the debug log. Scores now persist per lesson in `tutor-scores.toml` under your config directory.
- **`:tutor N` restarts a lesson you have edited.** On the lesson on screen it refused with "no write since last change"; on a lesson left open in another buffer it brought back the old text. It now always starts the lesson afresh.
- **Changing a buffer's major mode switches off the minor modes the old one switched on.** A mode can switch other minor modes on (the magit buffers switch on `magit-core-mode`), and those stayed on after the major was swapped away. Now they go with it, unless you switched one on yourself before the mode did or the new major uses it too (one you turn off and back on while the mode is still on stays the mode's, so `:diffoff` still takes a diff's highlight with it), in which case it keeps running. Switching a minor mode off likewise leaves alone any mode you had switched on before it. See [`modes`](help:modes).

## 0.10.13 — 2026-12-13

### Added
- **`:history jumps` lists the jump list; `:picker jumps` is gone.** The picker belongs to `jump-list-mode` now and is named `jumps-history`, like every other history. `:help history` is a new page listing every kind, its keys, what it records and what `<CR>` does; every history lists newest first. See [`history`](help:history).
- **Histories open with `:history`, everything else with `:picker`.** The two no longer overlap: `:picker <Tab>` lists no histories, and `:picker search-history` says to use `:history searches`. `:history <Tab>` lists every history, a plugin's included. See [`picker`](help:picker).
- **Plugin API 0.10.0: a picker source declares the history it lists.** `picker-source-spec` gains `history: option<string>`, the kind `:history <kind>` opens it by; `none` is every other picker. A kind is one word, lowercased, and belongs to the first source that declares it: a second claim is dropped with a warning. This is a new generation: every plugin is rebuilt against 0.10, and one that registers picker sources adds `history: None` to each spec.
- **A mode's `<Tab>` and your own `<C-o>`, `<C-i>` and `<Tab>` now win over the jump list.** The jump list's keys belong to the new `jump-list-mode`, on in every buffer, and rank beneath the buffer's major mode and your `init.rs` bindings: org's heading cycle and a foldable view's toggle keep `<Tab>` in their buffers, and rebinding a key replaces the walk everywhere. `g;` / `g,` rank the same way. A count steps that many positions (`3<C-o>`). See [`jump-list-mode`](help:jump-list-mode).
- **`g;` and `g,` go back and forth through the places you changed.** Each buffer remembers where it was edited, newest last: `g;` goes to the change before, `g,` to the one after, and a count steps that many (`3g;`). An Insert session, one operator or one command's edit is one change, and a change on the same line as the one before replaces it, so typing along a line is one stop. Undo and redo add none. The positions move with the text as you edit above them, and each buffer keeps its last 100. The keys belong to the new `change-list-mode`, on in every document. See [`change-list-mode`](help:change-list-mode).
- **`:history edits` lists every change you made to an open file, newest first.** Where `g;` walks one buffer's changes a step at a time, this lists them all, across files, with the line as it reads now; `<CR>` jumps to the one you pick. Buffers with no file, such as `*messages*`, are left out. `:history <Tab>` offers `edits`. See [`edits-history`](help:picker-edits-history).
- **`:plugins` shows the version of each plugin.** A VERSION column follows the name. A plugin says its version in its manifest (`version = "0.7.0"`); one that does not shows the tag its release install fetched, a bundled plugin shows lattice's own version, and anything else `—`. The SOURCE column names a release's tag only when the install is pinned to it (`release owner/org@v0.7.0`); an install that follows the newest release reads `release owner/org`. A plugin built with `--scaffold-plugin` gets the key, filled from its `Cargo.toml`. See [`plugins-mode`](help:plugins-mode).

- **Every form names its keys at the top.** A commit message, a note, a rebase todo, an org capture, `:llm-system`, `:report-issue`, `:customize` and an oil listing show a row reading `C-c C-c submit   C-c C-k discard`. A `:customize` view or an oil listing says `C-c C-c apply`, and a form that is also a file, such as an org capture draft, starts with `:w save`, since there `:w` keeps the draft and `C-c C-c` files it. In a view that already has a row at the top, such as `:customize`, the keys go on the line beneath it. A form a plugin declares gets the row too. `:set noform.show-hints` hides it. See [`form-mode`](help:form-mode).

### Changed
- **`<Esc>` when not typing in a terminal goes to the program.** In a terminal buffer the first `<Esc>` still stops typing, and an `<Esc>` after that is sent to whatever runs there, so `<Esc><Esc>` gives a program the `<Esc>` it needs: it interrupts Claude Code in a `:claude` buffer, which before took `<Esc>` and then `<C-g>`, and it reaches a nested vim or `less` without turning `terminal.esc-exits` off. While text is selected, `<Esc>` ends the selection as before.
- **`g;` and `g,` no longer walk named marks.** They walked the marks set with `mX`, oldest to newest, which is not what the keys do in vim; they now walk your changes. `'X` and `` `X `` still jump to a mark, and `:marks` lists them.
- **`:plugins` lists capabilities one to a line.** They were one comma-separated cell at the end of the row, and a plugin with several grants, org among them, ran past the window and wrapped back under the names. Each grant now has a line of its own under the CAPABILITIES heading, followed by any denied ones, marked `(denied)`, and a quarantined plugin's trap. The keys act on the plugin from any line of its row.
- **`<Esc>` when not typing in a terminal goes to the program.** In a terminal buffer the first `<Esc>` still stops typing, and an `<Esc>` after that is sent to whatever runs there, so `<Esc><Esc>` gives a program the `<Esc>` it needs: it interrupts Claude Code in a `:claude` buffer, which before took `<Esc>` and then `<C-g>`, and it reaches a nested vim or `less` without turning `terminal.esc-exits` off. While text is selected, `<Esc>` ends the selection as before.

## 0.10.12 — 2026-12-10

### Added
- **`:report-issue` files a GitHub issue from inside the editor.** It opens `*report-issue*`, a markdown draft that already carries the `:version` page; write what went wrong and `:w` (or `C-c C-c`). With the GitHub CLI, `gh`, installed and signed in, the issue is filed in the background, the draft closes and the echo line gives the issue's address; without it, GitHub's new-issue page opens in your browser with the title and description filled in, and a report too long to pre-fill goes on the clipboard to paste there. If `gh` fails or times out, nothing is retried, since the issue may already exist: the draft stays for you to check and file again, or to send through the browser with `:report-issue-in-browser`. A first line followed by a blank line is the title, as in a commit message; otherwise the first sentence is. `:q!` discards the draft. See [`report-issue-mode`](help:report-issue-mode).
- **`C-c C-c` and `C-c C-k` in every form.** A form is a buffer you submit rather than save: the `:llm-system` prompt, a `:customize` view, an oil listing, and magit's commit, note and rebase-todo buffers. In each, `C-c C-c` submits exactly as `:w` does, and `C-c C-k` discards the form and closes it. See [`form-mode`](help:form-mode).
- **Plugin API 0.9.0 — breaking.** The crates (`lattice-wit`, `lattice-plugin-sdk`, `lattice-plugin-sdk-derive`) and the WIT package (`lattice:plugin-host@0.9.0`) let a plugin mode declare what a native mode can: `mode-declaration` gains `form` (its buffers are forms, submitted with `:w` or `C-c C-c` and discarded with `C-c C-k`), `refresh-action` (what `gr` runs) and `fold-toggle-action` (what `<Tab>` runs), each naming one of the plugin's commands. A submit reports how it went with the new `form` effect, and one that finishes later posts `form-settled`. A name no command answers to drops that declaration with a warning, and the mode still loads. The new fields change a record plugins send, so a plugin built for 0.8 does not load: move its pin to `lattice-wit = "0.9"` and rebuild, passing `form: None, refresh_action: None, fold_toggle_action: None` where it registers a mode. Your `init.rs` needs the same if it registers modes; its `wit/` files update themselves the next time lattice builds it.

### Changed
- **Forms follow one set of rules for `:w`, `:wq`, `:q` and `:q!`.** A form you write once, such as the `:llm-system` prompt, closes when submitted and on every quit, and returns you to the buffer you opened it from: a quit in it never closes your window or the editor. A view you apply again and again, such as `:customize` or oil, stays open when submitted and keeps its quits exactly as before. In a form you write once, `:q` refuses while you have typed text you have not submitted, saying `form has unsubmitted changes (:w submits, :q! or C-c C-k discards)`, and `:qa` refuses while any such form holds that text. A refused submit leaves your text and does not let `:wq` quit.
- **`:w` commits in magit's commit buffer, and a refused commit keeps your message.** The commit, note and rebase-todo buffers are forms: `:w` does what `C-c C-c` does, `:wq` commits and closes, and `:q` refuses to drop a message you typed. The buffer now closes once git has taken the message rather than the moment the commit starts, so when git refuses (a failing hook, nothing staged) the buffer stays open with your message, ready to fix and commit again.

### Fixed
- **In a form that is also a file, `:w` saves it and `C-c C-c` submits it.** An org capture is a draft kept as a file, and `:w` saves it so you can close it and come back to it later. Making it a form would have turned `:w` into filing the capture, losing the only way to save a draft. In a form like that, `:w`, `:wq` and `:x` now write the file as they would anywhere, `C-c C-c` submits, and `:q` with unsaved text says `form has unsaved changes (:w saves, C-c C-c submits, :q! or C-c C-k discards)`.
- **Submitting or discarding a form from Insert mode returns you to Normal mode.** `C-c C-c` and `C-c C-k` work while you type, and a form that then moved you to another buffer as it closed, as `:llm-system` does when it applies the prompt, left you in Insert there, so your next keys went into that buffer as text.
- **A form whose submit fails to write keeps your text.** A submit that files text into another file, as an org capture does, closed the form even when that file could not be written, taking the unfiled text with it. The form now stays open, still modified, and `:wq` does not quit.
- **`<C-c>g` and `<C-c>f` work in `:claude`, `*compilation*` and `*shell-command*` buffers, and their stops are on `<C-g>`.** Each bound its stop to a bare `<C-c>`, which the keymap resolves before a second key can follow, so in those buffers every `<C-c>…` chord, magit's dispatch among them, stopped the work instead. `<C-g>`, the editor's cancel, is now the stop in all three: it already stopped a build or a `:!` command from any buffer, and in a `:claude` buffer (Normal-in-terminal) it now interrupts the agent and then cancels as usual. `:claude-interrupt`, `:compilation-kill` and `:shell-command-kill` are unchanged.
- **A mode's Normal-mode chord can run and then continue to the editor's own binding** (`fall_through`), as Insert and Select chords already could; a Normal chord declaring it was silently treated as replacing the editor's binding.
- **The gutter follows commits and pulls.** A tracked file's change signs compare it with `HEAD`, but they were recomputed only when the file was edited, so after a commit, pull, checkout or reset they kept showing changes that were already committed until you typed. The repository's `HEAD` and refs are now watched, and the gutter redraws on its own, whether the commit was made in magit, a terminal or another program.
- **A link nothing can open now says so.** Where no program can open a web page (over SSH, or with no `xdg-open`), following a link or a language server's request to show a page used to fail silently; the echo line now says it could not be opened.

## 0.10.11 — 2026-12-06

### Added
- **`q!` lists the shell commands you have run, to run again.** Every command run through the shell is kept: `:!cmd` and `g!`; a re-run with `gr` adds no second copy. `q!` in Normal mode, or `:history shell`, opens them newest first, and `<CR>` puts the one you pick on the `:` line as `!command` to edit, without running it. A script that `g!` ran over several lines is listed by its first line with how many more follow, and loads whole; the `:` line then shows `+N lines` after its first line, and `<CR>` runs all of it. The list lasts for the session. `:history <Tab>` now offers `shell`, and any kind `:history` does not know opens the picker of that name with `-history` added.
- **`q|` lists the commands you have filtered lines through, to filter again.** Every `:{range}!cmd` is kept, apart from the commands run with `:!`. `q|` in Normal mode, or `:history filter`, opens them newest first, and `<CR>` puts the one you pick on the `:` line as `.!command`: `<CR>` as loaded filters the cursor's line, and editing the `.` gives it another range. Nothing runs until you press `<CR>` on the `:` line. The list lasts for the session.
- **`:!!` runs the last shell command again, and `:{range}!!` filters through the last filter.** Each repeats its own kind: a command run with `:!` in between does not change which filter `:{range}!!` uses. With nothing to repeat either says `E34: No previous command`. `!!` followed by anything else is refused rather than handed to the shell, where a filter through it would have replaced the lines with nothing.
- **`g!{motion}` runs text from the buffer as a shell command.** `g!ip` runs a paragraph, `g!i"` the string under the cursor, `g!!` the cursor's line, and `g!` in Visual mode the selection. The text goes to the shell as one script, so a variable or `cd` on one line holds on the next. Its output goes to `*shell-command*`, as with `:!cmd`, where `<C-c>` stops it and `gr` runs it again. It works in every buffer, read-only ones included, and changes none of the text. For a script of several lines, the headerline shows its first line and how many more follow. `!` keeps vim's meaning: filtering lines through a command.

### Changed
- **`:help customize`** is the `:customize` view's own page: opening a view, changing and clicking values, `:w`, `:customize-save`, and every key and command in one place.
- **`:customize` values look like what they are.** Each value is coloured by kind: a switch that is on, one that is off, a value from a fixed set, free text. The window also draws a rounded box under each value, covering exactly its characters. The colours are theme elements (`field.toggle.on`, `field.toggle.off`, `field.choice`, `field.text`, `field.widget`).
- **Click a value in a `:customize` view to change it.** Clicking a switch's `true` or `false` writes the other one. Clicking an enum's value opens the list of its values at the value, each with its doc; pick one and it replaces the old value, or press `<Esc>` to leave it as it was. Either way the change is an ordinary edit: `:w` applies it and `u` undoes it. This works in the terminal and the window alike.
- **`:customize-save` keeps a view's values in your `lattice.toml`.** In a `:customize` view, it writes every value the file does not already hold, changing a key where the file sets it, in the form the file uses, and adding one it lacks above the file's first `[table]`. The file's comments and layout stay as they were. An option at its default that the file does not mention is left out. `:customize-save <file>` writes another file instead, given as an absolute path or under `~/`. It refuses while the view holds edits `:w` has not applied, and while the file is open in a buffer with unsaved changes. An option your `init.rs` also sets says so in the view, and saving it warns that `init.rs` applies after `lattice.toml`, so the saved value is not what the option will hold.
- **A `:customize` view completes values.** In Insert mode, `<C-Space>` after an option's `=` (or, with `completion.auto_trigger` on, typing a value's opening quote) offers the values the option allows, each with its doc, and `true` / `false` for a switch. Accepting a value typed without quotes adds them, so the line stays valid TOML.
- **Completion inside a string no longer goes silent where path completion is off.** Inside a string only file paths are offered, so they are not drowned out by other words; in a buffer without path completion that rule left the popup empty. It now applies only where path completion is on.
- **A `:customize` view marks a value `:w` would refuse as you type it.** The line gets an error sign in the gutter and the headerline names the problem, before you run `:w`. Nothing is added between lines, so the text never moves.
- **`<Tab>` folds an option's doc in a `:customize` view.** Each value now comes first, with its comments under it, so `<Tab>` on a value hides its doc and leaves the value, and `<S-Tab>` folds every option, leaving the group's values on their own. A fold stays as you left it when the view is read again.
- **`:customize` changes options: edit the values, then `:w`.** The view is no longer read-only. Edit any value as text and `:w` applies them all for this session, or none of them: if one value is refused, a key is not one of the view's options, or the text is not TOML, nothing changes, the echo says why, and a `✗ not applied` row marks each refused line until the next `:w`. A deleted line changes nothing; `:customize-reset` writes the default on the cursor's line for `:w` to apply. The headerline counts the changes not yet applied, and an option changed elsewhere shows in an open view without a keypress. An option read only at startup says it waits for a restart.
- **`:customize` shows options as `lattice.toml`.** `:customize window` opens `*customize:window*`, a buffer with one `key = value` line per option and comments under each giving its doc, its default, where its value came from (`default`, `from lattice.toml`, `set this session`), the values it allows, and whether it is read only at startup. Any line can be copied into `lattice.toml` as it is. `:customize rust-mode` shows the options a mode sets, and says what the mode sets each to. `:customize` with no name opens a picker over every group and mode, with each one's option count and doc. `gr`, or opening the view again, reads the values again. The help page it replaces, and its `customize-edit` links that put a `:set` on the command line, are gone. See [`options`](help:options).
- **`:w <path>` in an oil listing writes a copy instead of applying the edits.** It used to ignore the path and change the directory, as a bare `:w` does. It now writes the listing's text to `path`, as `:w <path>` does from any buffer, and leaves the directory alone. A bare `:w` still applies.

### Fixed
- **`init.rs` keeps building when the plugin API version moves.** Your `init/wit/init.wit` named the API version it was created with, and the API files the editor writes beside it moved to the new one: a package declared at two versions does not parse, so `init.rs` stopped building, and a config kept in git broke on whichever machine pulled the other version. The editor now removes that version line from your world file once, and your file never names an API version again. The API files it writes are listed in a `wit/.gitignore` it keeps up to date. If your config is already in git, untrack them once: `git rm --cached` everything in `init/wit/` except `init.wit`. Upgrading lattice no longer rebuilds `init.rs` and your plugins unless the API changed in a way that breaks them. `lattice --wit-sync` repairs a `wit/` the same way a build does.
- **`gr` in a `:customize` view with changes `:w` has not applied asks before reading the values again.** It did nothing at all, and said nothing, so it looked broken. It now asks whether to discard the changes: `y` reads the values again, `n` or `Esc` keeps them. Opening the view again still keeps them without asking. Nothing in the view reaches an option until `:w`.
- **Quitting stops the language servers and other processes the editor started.** They were left running, re-parented to init: rust-analyzer finished whatever `cargo check` it had begun, which on a large workspace loaded the machine for minutes after the editor was gone. Language servers, MCP servers, compile runs and plugin jobs still running at exit are now killed together with everything they started.
- **`:w` in an oil listing asks before deleting a directory that still holds something.** It deleted it, and everything under it, without a word. The question names the directories; `y` deletes them, and `n`, `q` or Esc leave the disk untouched and the edits in the buffer. An empty directory, a file or a rename is applied without asking. `:set nooil.confirm-delete` turns the question off; the option the oil page described did not exist until now.
- **`cc` in an oil listing leaves you typing the new name.** It cleared the row and dropped back to Normal. Oil's editing applied only part of what an operator did, so `dd` there did not yank either, and `p` after it put back whatever the register held before.
- **In Normal mode the cursor rests on the last character, never past it.** `$` left the cursor on the line break after the last character, and so did `j` or `k` onto a shorter line. From there `ciw` took the line break and joined the next line on. Insert mode still goes past the last character (`A`, `<End>`), and `$jj` and `jj` across a short line keep the column they were aiming for.
- **`dd` on an empty line deletes it, and `yy` there yanks it.** Both did nothing: the line has no text, and the operators stopped at the empty range before taking in its line break. `p` after such a `yy` put back whatever the register held before.
- **`}`, `ip` and `ap` reach the last line of the last paragraph.** In a file ending with a newline, which is nearly every file, the last paragraph was taken to end one line early: `}` did not move off it, and `dip`, `yip` or `vip` on it took only its first line.
- **`<C-h>` in the `:customize` picker opens its own help page.** It opened the general picker page instead.
- **A `:` line of several lines runs all of them, or none.** A command written over several lines in the expanded `:` line (`<C-x><C-e>`) used to run its first line and drop the rest without a word. Now `:!` runs the whole text as one script, and any other command refuses text of more than one line and says so.
- **`:customize magit`, `notifications`, `project`, `pane` and `plugin` open.** These five option groups were never registered, so `:customize` said there was no such group and its list left them out, although `:set` knew their options.
- **After `:w` in an oil listing, the cursor stays on its entry.** The listing is sorted again after the changes are applied, so a renamed file can move. The cursor used to stay on the same line number and land on a different entry; it now follows the entry it was on.
- **Changing an option that is read only at startup now says it needs a restart.** `:set ui.window.decorations=none` used to echo the new value as if it had applied, while the window kept its frame. It now warns that the change applies after a restart, and that `:set` lasts only this session, so the value must be in `lattice.toml` to survive the restart. It names the value still in effect. Setting it back to that value is an ordinary `:set`. `:describe-option` marks these options and shows both values while a change is waiting. The same applies to `ui.window.start-maximized` in the GUI and `ui.keyboard_enhancement` in the terminal. `:reload-config` no longer reports a restart when the files put back the value already in effect.

## 0.10.10 — 2026-12-04

### Added
- **Plugin API 0.8.0 — breaking.** The crates (`lattice-wit`, `lattice-plugin-sdk`, `lattice-plugin-sdk-derive`) and the WIT package (`lattice:plugin-host@0.8.0`) carry `open-prompt-payload.completion`: a plugin opening a prompt can pass the words `<Tab>` completes from, and the editor matches them itself, with no call back to the plugin on each key. The new field changes a type plugins send, so a plugin built for 0.7 does not load: move its pin to `lattice-wit = "0.8"` and rebuild, passing `completion: None` where it opens a prompt. Your `init.rs` needs the same, and its `wit/init.wit` package line moved to `@0.8.0` by hand.
- **`gf` opens the file named under the cursor, in every buffer.** Put the cursor on a path in a log, a build error, an import or a note and press `gf`. A relative path is looked for beside the current file, then in the project, then in the working directory; `~/` and absolute paths work too. Text files open in lattice, images and PDFs in their viewer, and directories in oil. A file lattice can't show, such as a `.zip` or a `.docx`, opens with the system's handler instead, and so does a URL. `gF` also goes to the line and column written after the name (`src/main.rs:42:7`, `Main.cs(42,7)`, Python's `line 42`), and `<C-w>f` opens the file in a new split. A name that isn't found is an error, and nothing opens. `<C-o>` comes back. See [`goto-file`](help:goto-file).
- **`gx` opens the URL or file under the cursor with the system's handler, in every buffer.** It was only in LSP buffers, where it follows the document link under the cursor, and in image and PDF viewers, where it opens the file shown; both still do.
- **In Visual mode, `gf`, `gF` and `gx` open what the selection names,** so a name with spaces in it, like `My Notes/plan.md`, can be opened.
- **`<Tab>` completes in a prompt that offers words.** A prompt that something opens to ask for a value can now come with the words it expects, such as a file's tags. `<Tab>` completes the word at the cursor the way it does on the `:` line: one match is put in outright, several extend the word as far as they agree and are listed with `(n/m)` on the prompt, `<Tab>` and `<S-Tab>` move through them, `<CR>` takes one and `<Esc>` puts back what you typed. A prompt that takes several words, like `:work:health:`, completes only the one you are on. Prompts that offer no words are unchanged. See [`prompt-line-mode`](help:prompt-line-mode).

### Fixed
- **`auto-pair.close-key` is gone, because it never did anything.** Setting it left the manual close key on `<C-j>`. The key is a binding, so choose another the way you choose any key: in `init.rs`'s `register_keymap`, bind it in insert mode to `auto-pair-close-manual`, as in `keymap::register_binding(BindingMode::Insert, "<C-l>", "auto-pair-close-manual")`. A `lattice.toml` or `init.rs` that still sets `auto-pair.close-key` is told the option does not exist, instead of being silently ignored.
- **Files git ignores no longer show every line as added.** A file inside a git repository got the change gutter whether git tracked it or not. A build output, a log or a `.env` file has no version in `HEAD` to compare with, so every line was marked `+`. Now only a file git tracks, committed or staged with `git add`, gets the gutter. A new file you have not added yet has none either, as in gitsigns, VS Code and Helix.
- **The change gutter shows where lines were deleted.** It marked added and changed lines but nothing for deleted ones, so removing a block left no trace beside the code. Now `_` marks the line the deleted lines came after, and `‾` marks the first line when the top of the file was deleted, as in vim-gitgutter and gitsigns. The marked line is not coloured, since it did not change. A diff in panes is unchanged: it already shows deleted lines as rows of their own.

## 0.10.9 — 2026-12-02

### Changed
- **A tracked file's changes no longer colour its text.** A file in a git repository had a background behind every line you had changed, and a stronger one behind the changed words, for as long as it was open. That made the code harder to read, and `:diff-gutter-mode` turned off only the signs. Now the file shows its signs in the gutter and its text stays plain. The colours have a mode of their own, [`diff-highlight-mode`](help:diff-highlight-mode): `:diff-highlight-mode` turns them on or off for the buffer you are in. A diff you open still has them in every pane, and you can turn them off in any pane without ending the diff. Magit's diffs look the same as before.
- **Building Lattice from source takes less time.** The build tried to compile 34 test and bundled plugins even without the `wasm32-wasip2` target, when none of them could succeed. It now skips them and says so once. With the target installed, they share the dependencies they have in common instead of each compiling its own copy. Plugins that do not compile still fail the build.

### Fixed
- **The terminal UI no longer crashes when a language server's position falls inside a character.** While you type, the server's positions are briefly out of date. On a line with characters that aren't plain ASCII, such as `é` or `ც`, an underline or a highlight could start or end part-way through one, or an inlay hint could land there. Drawing that line crashed the editor, losing unsaved work. An underline or highlight now covers the whole character, and a hint goes after it. A completion label that isn't the text being matched, such as `•include` for `include`, could crash the same way. The window had the same gap in how it draws the block cursor, which is closed too.
- **Closed folds stay closed, on the right lines, when you add or remove lines above them.** With a language server, adding a line above closed folds reopened them all. With `foldmethod=syntax`, they stayed closed over the wrong lines, hiding code that was not theirs, until your next edit. Folds now move with their text on the edit itself, including `zf` folds. They are worked out again when the parse or the server's answer for that edit arrives, without waiting for a key, so a block you have just typed can be folded straight away and stays open whatever `foldlevel` is. With either method, a key no longer waits for the whole file's folds to be worked out first. The background behind code blocks in Markdown also updates when the parse arrives.
- **Working out syntax folds takes much less time in large files.** The search now skips code that fits on one line, where nothing can fold. In a 63,500-line Rust file it takes about 17 ms instead of 67 ms. This covers every bundled language, and plugin languages whose fold query is a plain list of node kinds. Other plugin languages fold as before.
- **Syntax folds no longer hold up typing.** With `foldmethod=syntax`, or `lsp` before the server answers, the editor searched each new parse for folds itself, and a key pressed during the search waited for it: about 18 ms per parse in a 63,500-line file. The search now runs beside the parse, after the new colours are shown, and stops when you type again, because its answer would already be out of date. Folds still move with their text as you type and arrive without a key. The background behind Markdown code blocks is worked out the same way.
- **A language server is asked about each edit once.** For semantic colours, inlay hints, diagnostics and code lenses, Lattice asked again each time it woke while waiting for an answer, giving up on the previous request each time. A slow server answered none of them, and a server that finishes abandoned work, such as `rust-analyzer`, answered them all: 45 edits to a 63,500-line file brought 289 semantic-colour answers, 687 MB of them, which slowed typing. It now asks once per edit. When the server says its answers have changed while one is on its way, it asks once more after that answer, without waiting for a key. A request the server gives up on because something else changed is asked again. Inlay hints in a file shorter than the window were asked for over and over even with nothing typed; they now are not. `<C-l>` no longer lets an answer on its way clear the semantic colours until the new ones arrive.
- **Folds from a language server stay while you type.** Lattice asked the server for folds again and again for the same edit, giving up on the previous request each time, and treated a request it gave up on as "this file has no folds". While the server caught up, folds could switch to the syntax ones and back, and in a large file working out the syntax ones slowed typing. It now asks once per edit and keeps the folds it has until the server answers. A file opened before its server is ready gets the server's folds without an edit first, and an empty answer no longer waits for a keypress to take effect.
- **Blocks that start with the same line fold separately.** Every block with the same first line, such as `fn new() -> Self {`, took the first one's open or closed state on your next edit, so closing one of the others did not last. Matching folds to the ones they replace is also much faster in files with thousands of them.
- **Files with many folds no longer slow down each time folds arrive.** With more than 99 folds in a file, opening it, switching to it and every answer from a language server compared each fold with every other to apply `foldlevel`. With about 13,000 folds, that took around 60 ms each time; it now takes about half a millisecond, or nothing when no fold is new.
- **`ui.diff.line-backgrounds=false` works in diffs, not only in magit.** It is meant to remove the background behind whole lines wherever a diff is shown, but it had no effect on a file in a diff or on a tracked file. Now it does, and the background behind changed words stays.

## 0.10.8 — 2026-11-30

### Added
- **`dq` ends a diff and leaves the main file.** In any pane of a two- or three-way diff, `dq` (or `:diff-close`) ends the diff, closes its other panes and puts you back in the file you started from: the one you ran `:diffsplit` or the first `:diffthis` in, or the working file for magit's `dv` and for a git conflict. Other files stay open in `:ls` with any unsaved edits, and panes outside the diff stay. The read-only copies a diff opens, such as git's version of the file, are deleted; if you changed one, `dq` refuses and `:diff-close!` discards the change. A review waiting for an answer still ends with `:diff-accept` or `:diff-reject`.

### Fixed
- **The window types what your keyboard types on Linux.** It used the name of each key instead of the character it types, so on many non-US layouts it typed the wrong letter or nothing: German `ö` typed `;` and `ß` typed nothing, French `é` typed nothing, Russian `о` typed `j`, and AltGr+E typed `e` instead of `€`. With Caps Lock on, letters stayed lowercase, and the number pad's `+`, `-`, `*`, `/` and `.` did nothing. Now you get the right text wherever you type: Insert and Replace, the `:` line, search, prompts, pickers and terminals. Dead keys and the Compose key work too, showing the accent while you type, and the window now accepts text from input methods, though that has not been tried with a real one. Normal mode still uses keys as pressed, so `j` moves down on a Russian layout. The terminal UI was not affected.
- **Dead keys work in Normal mode in the window on Linux.** The window ran some dead keys as commands straight away. On a US International layout, `"` then Space acted as `"` twice, and `~` changed case before you pressed Space. A dead key now waits for its result, as it does in a terminal. Keys in a Compose sequence no longer run commands, and the number pad's `+`, `-`, `*`, `/` and `.` act like the same keys elsewhere on the keyboard, so `/` starts a search.
- **Caps Lock works in Normal mode in the window on Linux.** With Caps Lock on, `j` now runs `J`, and Shift makes it `j` again, as in a terminal. The window ignored Caps Lock there before. Letters that aren't A to Z, such as Russian ones, still use the key as pressed, and Ctrl, Alt and Super shortcuts don't change.
- **`f`, `t`, `r` and surround use the character you type in the window on Linux.** They used the name of the key, so on a Russian layout `f` could not find `о` and `r` could not write it. Now they take what your keyboard types, including accents made with a dead key or the Compose key. Marks, registers and macros still go by the key you press, so `mj` sets mark `j` on any layout, and so does the register after `<C-r>` in Insert. The terminal UI still uses the character typed for all of them, because that's all a terminal sends.
- **Replace mode in the window keeps the spaces in text it is sent.** Text that didn't come from pressing keys, such as a phrase from an input method or dictation, lost its spaces there, so `a b` became `ab`. Pressing Space always worked.
- **A buffer no longer stops taking edits when its text shrinks at the wrong moment.** An AI answer, an AI rewrite, a snippet or a plugin can mark a place in a buffer to come back to. If another edit shortened the text just before the mark arrived, the mark was past the end, and the next write there crashed the part of the editor that owns the buffer. Nothing could edit it after that. Such a mark now counts as deleted, so an answer going there stops with a message.
- **Looking up a key is much faster.** In any buffer with a mode active, each lookup copied the whole built-in keymap to add the mode's keys, which took about 83 µs. It now takes well under a microsecond with three modes active or twelve. Which-key's popup had the same cost. Nothing about which binding wins has changed.
- **Every file in a diff is marked on its own lines.** In a `:diffthis` group, the first file showed the second file's signs and line colours, at the second file's line numbers, and the other files showed none. The changed words were highlighted on the wrong lines too. A git conflict had the same problem: the working file was marked using ours' line numbers, and ours and theirs were not marked. In a three-way `:diffsplit`, the third file was not marked. Now every pane is marked, and the modeline's `+N ~M` shows in whichever one you are in. In a conflict, lines the merge brought in show as added in the working file.
- **A conflict where our side deleted the lines can be resolved.** `diff-conflict-mode` and its keys, such as `d3o`, did not come on when ours had no lines left there and the file had no other conflict.
- **Change signs appear without pressing a key.** The signs for an edit to a tracked file, the gutter that comes back when a diff ends, and a `:diffthis` diff were worked out in the background, but nothing redrew the screen when they were ready, so they waited for your next key.
- **Diff commands leave a tracked file's gutter alone.** The comparison against `HEAD` behind the gutter was treated as a diff you had opened. Outside a diff, `:diffoff` removed the gutter, and `:diffget` replaced your change with the version in `HEAD`. Now `:diffoff` has nothing to end there, and `:diffget` / `:diffput` say the buffer is not in a diff. `]c` / `[c` still move between the gutter's changes.
- **`:diffthis` works on tracked files.** It refused a file in a git repository, saying it already had a diff. The file now joins, and gets its gutter back when it leaves.
- **The first file can leave a `:diffthis` group.** When it did, the others' diff was still tied to it: `:diffoff` or `dq` in the file that had left ended their diff. After `:diffoff!`, the next `:diffthis` always starts a new group.
- **`:diffthis` keeps track of a file that changes panes.** If you marked a file, split the window and opened another file with `:e`, the marked file was now in the new pane, and `:diffthis` lost track of where it was. The panes did not scroll together or line up, and `:diffoff` in the marked file ended the diff for every file instead of taking that one out.
- **`:terminal` opens a shell on Windows without setup.** It used `SHELL`, or `/bin/sh` if that was not set. Windows normally has neither, and cannot start a `SHELL` such as `/usr/bin/bash`. In those cases it now uses the shell in `ComSpec`, or else `cmd.exe`. An empty `SHELL` counts as unset on every platform.
- **`:diffsplit` keeps your place.** The file you ran it from could jump back to where its cursor was when its pane last lost focus, because the split did not save the cursor first.
- **Git's copy of a file no longer counts as modified when it opens.** Magit fills the file-at-a-revision buffer itself, and that fill was counted as your unsaved change.
- **A file opened from the command line shows its changes in the gutter.** `lattice notes.md` opened the file under the bare name you typed, which does not say which folder it is in, so it was never compared against `HEAD`; `lattice ./notes.md` was. The path is now made absolute when the editor starts, as `:e` does, so it no longer depends on the working directory, and a later `:cd` cannot change which file `:w` writes.
- **On Windows, a tracked file's changes show in the gutter however its path is written.** A file opened by its full path in the form Windows itself returns, which starts with `\\?\`, was treated as outside its repository and got no gutter. Magit's commands for the current file had the same problem. And for a file in a folder, git was asked for its version with `\` instead of `/` in the path. Git doesn't find such a file, so every line showed as added, and magit couldn't show the file at a revision. Two cases are fixed on every platform: a file reached through a symlink to its repository gets its gutter, and one opened with `..` in its path, such as `lattice sub/../notes.md`, no longer shows every line as added.
- **A tracked file's changes show in the gutter.** A file in a git repository is compared against `HEAD` when it opens, to mark its changes in the sign column, but the comparison only ever had the `HEAD` side and so found nothing to mark: no signs, no `+N ~M` count, and nothing for `]c` / `[c` to jump to, however much the file differed. It now compares `HEAD` with the buffer, as soon as the file opens and again when a diff hands the file back.
- **A file in a git repository keeps its folds.** Since 0.10.7 a file opened with `:e`, or from a picker, inside a git repository had no folds at all, whatever `foldmethod` said. The comparison against `HEAD` that draws a tracked file's gutter turned `diff-mode` on, as if the file were being diffed, and `diff-mode` now sets `foldmethod=diff`. `diff-mode` now comes on only in a diff you open (`:diffsplit`, `:diffthis`, magit's `dd`, a conflict). The gutter's signs, `]c` / `[c` and the `+N ~M` count are a mode of their own, [`diff-gutter-mode`](help:diff-gutter-mode), so a tracked file keeps them. `do` / `dp` are for diffs only, as in vim.

## 0.10.7 — 2026-11-28

### Changed
- **`:reload-config` reloads the whole configuration.** It used to rebuild `init.rs` and pick up new `[plugins]` only, so any other edit to `lattice.toml` needed a restart. Now it re-reads `lattice.toml` and the project's `.lattice/config.toml` first, then `[plugins]`, then `init.rs`, the same order as startup. An option whose line you deleted goes back to its default, unless you changed it since with `:set`; `*messages*` lists each one. LLM providers and profiles (`[llm]`) are re-read too; MCP servers already running keep their settings until restart, and the reload says so if they changed. A language server whose `[lsp.<server>]` settings changed is told so, without a restart, and snippet packs are read again. A setting that is only read at startup (the GUI window's decorations, the terminal's key reporting) is named in `*messages*` as taking effect at the next start.

### Added
- **`]n` / `[n` jump between conflicts.** In a conflict session they move to the next / previous conflict and pass over the regions git merged cleanly, which `]c` / `[c` stop at. They wrap at the ends, like `]c`.

### Fixed
- **The WSL clipboard tests no longer fail now and then with "Text file busy".** The test wrote its stand-in `win32yank.exe` itself, so a test forking on another thread could briefly hold the file open for writing and make it impossible to run. A `cp` child now puts it in place.
- **An inline image takes one line in the terminal, not eight.** The terminal shows an image as its caption (the alt text, or the file name), but each one reserved eight rows with the caption in the middle, so an org note with images was mostly blank space. Now the caption takes one row. The GUI, which draws the picture, is unchanged.
- **A prompt that follows a plugin's picker shows at once.** Choosing an entry in a plugin's picker that then asks a question, such as org-clients' capture asking for the client and then `Decision:`, often showed the question only after another key press. It now appears as soon as the picker closes, in the terminal and the GUI.
- **Resolving a conflict no longer freezes the editor.** Opening a conflicted file from magit (`dd` on an unmerged file) and moving with `j` could hang the editor for good, most often in org files. A fold over unchanged lines and a fold over an org heading could overlap, and moving the cursor out of them bounced between the two forever.
- **A conflict opens in three equal panes.** Ours, the working file and theirs each get a third of the width; before, ours took half and the other two a quarter each.
- **A diffed buffer folds by the diff alone.** While a buffer is diffed it uses `foldmethod=diff`, as vim's `:diffthis` does: only the unchanged stretches fold, so an org file's headings no longer fold the conflict out of sight in the middle pane. `:diffoff` gives the buffer its own fold method back; `:setlocal foldmethod=…` still wins.
- **A conflict opens on the conflict.** Resolving a conflicted file from magit puts the cursor on its first `<<<<<<<` line, with ours and theirs scrolled alongside. Before, it opened at the top of the file, and in a merge the first change is often a region git had already merged cleanly.
- **No character hides under a split's divider.** In side-by-side panes the `│` divider is drawn over the left pane's last column, and that column still counted as text width, so a wrapped line lost one character at every wrap point. The pane's text now stops short of the divider.
- **Diff alignment rows no longer leave old text behind.** The blank rows that keep side-by-side diff panes aligned were sent to the terminal as NUL characters, which shifted the rest of the row's update and left a character of the previous screen in each row. They paint as spaces.
- **The project menu offers Magit again.** After choosing a project with `C-x p p`, the menu had lost its `m Magit` row since 0.10.3 narrowed which editor commands a plugin may run. It is back, and opens the chosen project's status buffer.

### Documentation
- **org-clients is listed.** The plugin that keeps one org file per client has a page under [plugins](https://dhruvasagar.github.io/lattice/plugins/), and the README, `:help org` and the FAQ point at it. `:help plugins` explains what `:plugins` shows for a plugin waiting on another it requires. The FAQ no longer says org has to be built from source.

## 0.10.6 — 2026-11-27

### Added
- **An agenda source can add to the project root instead of replacing
  it.** An empty entry in a scanned-excerpt source's `roots()` now means the
  project root, so org can keep scanning it when you set no
  `org.agenda-files` and another plugin adds a folder.
- **A plugin can require another plugin.** A manifest's `requires = ["org"]` names plugins that must be loaded first. A plugin whose requirements are not loaded waits, listed in `:plugins` as *waiting for `org`*, and loads as soon as they are, whatever order your `lattice.toml` or `init.rs` declares them in. Unloading a plugin unloads what requires it first and keeps those waiting, so reloading it brings them back. Two plugins that require each other are both refused, and `:plugins` names the cycle.
- **Plugin API 0.7.1.** The crates (`lattice-wit`, `lattice-plugin-sdk`, `lattice-plugin-sdk-derive`) carry `config.accept-contributions` and `config.contribute-option`, the option contributions below. The WIT package stays `@0.7.0`, so plugins built for it keep loading; any plugin is rebuilt once, as after every change to the API, because its build stamp no longer matches.
- **A plugin can add to another plugin's option without overwriting yours.** An option's owner can accept contributions (`accept-contributions`); another plugin then adds a value under its own name (`contribute-option`), checked against the option's shape, and the owner reads them beside your value (`option-contributions`) and decides how they combine. Your own value is never changed, `:describe-option` lists what each plugin contributed, and unloading a plugin takes its contributions away. An option a plugin's file or process access follows cannot accept contributions. These are new plugin-API calls, published with the next API release.

## 0.10.5 — 2026-11-26

### Added
- **Plugins without a Rust toolchain.** `lattice.toml` can declare plugins published as releases: `[plugins.org]` with `release = "owner/name"` and optionally `version`, `sha256` and `enable-mode`, or the one-line `org = "owner/name@v0.2.0"`. They install at startup like `init.rs`'s `require-release`, so you no longer need an `init.rs` just to use plugins. A plugin named in both files takes `init.rs`'s declaration, with a warning when the two differ. An entry that cannot be read, such as one naming a `git` source or a misspelt key, is skipped and listed in `:plugins` with the reason. A project's `.lattice/config.toml` cannot declare plugins. `:reload-config` installs a plugin you have added since startup, with or without an `init.rs`. `:plugins` names the file that declared each plugin.

### Fixed
- **The `init.rs` grammar example in `:help init` compiles again.** Its callbacks had not followed the plugin API since operators, motions, text objects, actions and ex-commands started receiving the buffer and its parse tree, so a config copied from it failed to build. It now has the current signatures and builds against plugin API 0.7.

### Documentation
- **Installing and configuring a plugin from one file.** `:help plugins` has a section on `[plugins.<id>]` in `lattice.toml`: the table and its shorthand, pinning a `version`, what is refused and why, how it combines with `init.rs`, and that a project config cannot declare one. `:help org`, `options.md` and the site's org page show org installed and configured from `lattice.toml` alone, and list babel, export and the assistant among what org gives you.
- **The site's sidebars are grouped.** The user guide's longer sections split into titled groups (buffers and files, finding things, images and PDFs; configuring and plugins; using models and seeing what is sent), the reference gains Pickers and Plugin views groups, and the developer docs get a sidebar of their own, grouped the same way, with short labels in place of full page titles.
- **Two demo scripts.** `docs/media/demo-script.md` gives each of the editor's differentiators a section, including editing search results and directories through to disk, and installs org from `lattice.toml` in a short teaser; `docs/media/org-demo-script.md` is org's own tour. Every keystroke in both was driven against a real build, and each lists the bugs that run found and what they rule out on camera.

## 0.10.4 — 2026-11-26

### Added
- **Plugin API 0.7.0 — breaking.** The crates (`lattice-wit`, `lattice-plugin-sdk`, `lattice-plugin-sdk-derive`) and the WIT package (`lattice:plugin-host@0.7.0`) carry `write-file`, the `flag` row on transient menus, posted opens and confirms, a confirm's `no-action`, and `display-buffer`. The `flag` arm changes a type plugins return, so a plugin built for 0.6 does not load: move its pin to `lattice-wit = "0.7"` and rebuild. Your `init.rs` needs the same, and its `wit/init.wit` package line moved to `@0.7.0` by hand.
- **A plugin can ask before running something, from the background.** A plugin finishing work it started from your key can show a yes/no question, for example how many code blocks an export is about to run, and `y` runs it. The command it names is checked as for any other.
- **A plugin can show its output without taking your window.** `display-buffer` shows a file, or one of the plugin's own buffers, in a split, a vertical split or a background tab, and leaves the cursor where you are typing. A pane already showing it is reused, so showing it again refreshes it in place. As with a plugin's other opens, a file must be inside the directories the plugin may read or write.
- **A yes/no question's `n` can be an answer.** A question may name a command for `n` as well as `y`, as org export does: `n` to "Export runs 3 blocks?" still exports, with the results already in the file. `q` and Esc then dismiss without doing either. A question naming an unknown command for `n` is not shown, and the echo names the command.
- **A plugin can open the file its background job made.** When an export or another long job finishes, the plugin can open the result in the editor or in your system's viewer without you pressing anything. Only a file inside the directories the plugin may already read or write is opened, never a web page, and never by discarding unsaved changes; anything else shows a warning naming the path.
- **Plugin menus can have switches.** A plugin's transient menu can now carry on/off rows that flip in place when you press their key, as magit's `-a` / `-f` do, and the command you then fire receives them. Org export's dispatcher uses them for "subtree only" and "body only".
- **A plugin can write a file and know it is there.** `host-services.write-file` writes a whole file and returns once it is on disk, so a program the plugin starts next reads what was written, which the `write-to-file` effect cannot promise. It needs the plugin's `fs:write` grant, refuses a file you have open with unsaved changes, naming the buffer, and an open buffer with nothing unsaved reloads as for any change made outside the editor.

### Fixed
- **On Windows, a plugin can open a file it made by its `file:///C:/…` URI.** The URI was read as the path `/C:/…`, which names nothing there, so the open was refused as outside the plugin's directories.
- **Reloading a PDF no longer marks it modified for a moment.** A reload rewrote the page list even when the pages had not changed, and the buffer showed as modified until it was marked clean again.
- **A PDF being recompiled no longer flickers to an error or a stub.** A compile writes its PDF a piece at a time, and a reload that caught it halfway showed "not a readable PDF", or the first few pages with your place moved to the last of them. A PDF that has not been written to its end is now left on screen as it was, and the finished file reloads at the page you were reading.
- **A plugin can no longer write outside its granted directories through a broken symlink.** A symlink in a granted directory that pointed at a file that did not exist yet passed the check, and the write then created that file wherever the link pointed. Such a link is now refused for reading, writing and deleting.
- **A plugin's request to open a `file://localhost/…` URI is refused**, naming the form to use. It was checked against the plugin's grants as a relative path while the system opener read the absolute one; a plugin posts the absolute path (`file:///…` or `/…`).
- **A PDF that mixes page sizes draws each page at its own size** in the GUI. A landscape page next to portrait ones was drawn ahead into its neighbour's box and kept those pixels when it came into view. Turning pages also does less work on the interface thread: a page's pixels are prepared in the background with its render.
- **Going back to a buffer puts the cursor where you left it**, as vim does. `:b`, `:bn`, `:bp` and a plugin reopening its own buffer all landed on the first line. A buffer that got shorter while you were away puts the cursor on its last line, and a buffer the window has not shown before still opens at the top.

## 0.10.3 — 2026-11-24

### Added
- **`gx` in a PDF or a picture opens it in the system's viewer.** `:help pdf-mode` and `:help viewer-mode` describe the reading keys, reloading, and making lattice your PDF viewer.
- **Open PDFs with lattice on Linux.** The `.deb` and the AppImage list lattice under "Open with" for PDF files, and change nothing else. `xdg-mime default com.lattice-editor.lattice.desktop application/pdf` makes it the default.
- **`R` reloads a PDF or a picture**, as `:e!` does, at the page you were on.
- **Reading keys in a PDF.** `J` / `K` turn pages, and `<Space>` / `<S-Space>`, `<C-f>` / `<C-b>` and `<PageDown>` / `<PageUp>` turn one page with that page at the top. `q` closes the PDF, or a picture, as `:bd` does. The modeline shows `page 3/12`.
- **`ui.modeline.position-format`** sets what the modeline's position shows, as vim's `'rulerformat'`: `{line}`, `{col}` and `{lines}`, default `{line}:{col}`. A mode can set its own, as PDF buffers do.
- **`:e paper.pdf` opens the PDF as a list of its pages.** It used to fail, because the file was read as text. The buffer has one line per page, `Page 3 of 12`, so `G`, `gg`, `j`, `k`, marks and the jump list move between pages. It is read-only, and `:w` cannot replace the PDF with that list. A file that is not a readable PDF says why in one line. In the GUI, each page is drawn below its line, filling the window, sharp on a high-density display. Pages render in the background, the one being read and its neighbours first, and the terminal shows the page list. `media.cache-mb` (default 256) bounds the memory decoded pictures and pages may use; what is on screen is never dropped.
- **A plugin's options can say which programs it may run.** A plugin asking for `proc:spawn:{org.babel.languages:command}` may run exactly the `command` of each entry you put in that option, and nothing until you add one: not even a default the plugin ships counts. Changing the list restarts that plugin, the plugin cannot change it itself, and a refused run names the option. User-installed plugins could not run programs at all before; bundled ones still may hold the unbound `proc:spawn`. See "What a plugin may run" in `docs/user/plugins.md`.
- **A directory grant can follow a list**: `fs:write:{org.babel.tangle-directories}` lets a plugin write under each directory in that option, and `:plugins` lists each one.
- **A plugin can give one of its features its own on/off switch.** A manifest's `mode_gates = { "org-babel-mode" = "org.babel.enabled" }` makes that mode follow its option as well as `<plugin>.enabled`: turning the option off removes the mode's keys and commands while the rest of the plugin stays on, and turning the plugin off and on again leaves it off.
- **Plugins can apply edits from the background.** `host-services.post-effects` lets a plugin's event handler, which runs off the keystroke, hand the editor effects, such as writing a finished job's output into a buffer. They show without a keypress and pass the same checks as an action's. Only what a background result needs is accepted: edits, file writes, tracked ranges, a result buffer and echoes.
- **Plugins can read back the buffer they are working in.** `host-services.buffer-text` gives a plugin the current text of a buffer one of its own modes is active in, from any seam, including the event handler where a finished job's result arrives. Any other buffer reads as nothing, so a plugin cannot see what you have open elsewhere. A mode that is on in every buffer (`global` or `universal`) does not count, so declaring one gives a plugin no reach.
- **A plugin can feed a program it runs.** `host-services.spawn-interactive` starts a program as `spawn-process` does, under the same `proc:spawn` grant, with its stdin left open. `write-job-stdin` sends it input and `close-job-stdin` ends it. Input written straight after the call is kept, not lost, and a plugin can write only to programs it started itself. For a long-lived interpreter that several calls share, such as org babel's `:session`.
- **A plugin can write a whole file.** `write-to-file`'s new `whole` anchor replaces a file's entire text as one edit, so one `u` in that buffer undoes it, and creates the file when it is missing. It is for files a plugin generates, such as org babel's `:tangle` targets, and it is checked against the plugin's `fs:write` grant like any other write. A file you did not have open is opened unlisted, so writing several does not fill `:ls`.
- **Plugin API 0.6.0 — breaking.** The crates (`lattice-wit`, `lattice-plugin-sdk`, `lattice-plugin-sdk-derive`) and the WIT package (`lattice:plugin-host@0.6.0`) carry `post-effects`, `buffer-text`, `spawn-interactive` with job stdin, `write-to-file`'s `whole` anchor and the command rules under Security below. A new arm on `file-anchor` changes a type plugins return, so a plugin built for 0.5 does not load: move its pin to `lattice-wit = "0.6"` and rebuild. Your `init.rs` needs the same, and its `wit/init.wit` package line moved to `@0.6.0` by hand.

### Security
- **A plugin can no longer run another plugin's commands.** Any plugin could name any other plugin's command, from an action, a picker row, a prompt or a menu row, and the editor ran it with your authority: a plugin could start org's babel runner, or another plugin's delete verb. A plugin may now name its own commands, the editor commands opened to plugins, and the commands another plugin lists in its manifest's new `exported_commands`. A `project.switch-commands` entry naming another plugin's command is refused unless that plugin exports it.
- **A project's `.lattice/config.toml` can no longer widen what your plugins may do.** A cloned repository could carry a project config naming the programs org's babel may run (`org.babel.languages`), the directories it may write (`org.directory`, `org.babel.tangle-directories`), or turn a plugin's mode back on, and opening the project applied them over your own settings. Those options now come only from your `lattice.toml`, `init.rs` and `:set`; a project file's value for one is skipped, with a message naming the key, and your own value stands.
- **A plugin can no longer run an editor command it was not given.** Any plugin could name a command for the editor to run — from an action, a picker row, a prompt, a confirm or a menu row — and the editor ran it with your full authority: `shell-command` or `!` ran a program without the plugin having `proc:spawn`, and `set` changed the options that decide which directories and programs a plugin may use. A plugin may now name only commands a plugin registered, plus the editor commands opened to plugins (today `:llm`, whose tool calls already ask you first). Anything else is refused with a warning naming the command. Setting an option that a plugin's grant follows is refused the same way, and a plugin terminal that runs a command now needs `proc:spawn`. Your `init.rs` is not affected. A plugin that ran any other editor command this way now gets that warning; the matching effect (`save-buffer`, `open-buffer`, …) is the way to do the same thing.
- **A plugin can no longer turn its own feature back on.** `org.babel.enabled = false` (or `<plugin>.enabled = false`) is how you turn a plugin's mode off, and the plugin could set it back to `true`. A plugin's mode switches are now settable only from your configuration, as the options its file and process grants follow already were. Turning a mode on or off with `enable-mode` / `disable-mode` is likewise reserved to your `init.rs`; from any other plugin it was a way around the same switch, and a way to turn another plugin's modes off.
- **A plugin can no longer type into your terminal without `proc:spawn`.** Any plugin could send keystrokes to the focused terminal, which in a shell is running a command, and could open a shell with environment variables of its choosing (`BASH_ENV`, `PROMPT_COMMAND`) that run code as it starts. Both now need the `proc:spawn` capability, as running a command already did. Opening a plain shell, as `:project-shell` does, still needs nothing.

### Fixed
- **The cursor no longer sits past the end of a buffer rewritten shorter.** A view whose contents are replaced with fewer lines, such as a PDF reloaded with fewer pages, left the cursor on a line that no longer existed. It now moves to the last line. A cursor on a line that still exists is not moved.
- **A PDF or a picture rewritten on disk reloads where you were reading it.** It used to say the file was "no longer available on disk", and in the GUI it kept drawing the old pages. Now it reloads on its own, keeps the page and the scroll, shows the old pages until the new ones are drawn, and moves to the last page if pages were removed.
- **`<C-f>`, `<C-b>` and `<C-d>` in the GUI no longer overshoot a document with pictures.** A line with a picture below it counted as one line, so a screen scroll skipped every picture on the way and landed a screenful of lines later.
- **`:bd` returns the pane to the buffer it showed before**, as vim's does. It went to whichever open buffer had been opened first.
- **`lattice diagram.png` and `lattice paper.pdf` open from the command line.** They failed with "stream did not contain valid UTF-8": a file named on the command line was always read as text, while `:e` knew to skip that read for a picture or a PDF. Both now open through the same function.
- **`#[derive(ConfigShape)]` compiles for a record with a field named `value` followed by others.** Each field was read into a variable named after it, so a `value` field took the place of the derive's own `value` argument, and the build failed for every field after it, with an error naming none of them. Fields are now read under names of their own.
- **`:diffsplit <file>` no longer fails at random on a file in a git repository.** It opens `<file>` and then claims both buffers; the gutter signs' diff against HEAD for the newly opened file was registered on another thread and could land in between, so the split opened but the diff was refused as "already participates in a diff session". The claim and that registration now take turns, so each sees the other whole.
- **`o` / `O` on an org headline or list item no longer folds the new line shut.** While any other buffer that folds was open (the agenda, search results, an LLM chat), the new line landed inside a closed fold and everything typed into it stayed hidden. The keystroke itself had been fixed before; a refresh that runs between keystrokes still applied org's collapsed-overview folding to the fold the edit had just created. Folds an edit creates now stay open there too.
- **The clipboard works under WSL, in the terminal and the GUI.** The terminal copied through an OSC52 escape sequence, which a Windows Terminal + tmux session never passed on, so nothing arrived in Windows, and the terminal build could not paste from Windows at all. Inside WSL, lattice now copies and pastes through `win32yank.exe` when it is on your `PATH`, else PowerShell, whatever the terminal or multiplexer. A paste right after a yank pastes the yank, even before it has reached Windows.
- **Magit can start a new branch from a remote branch.** The base picker behind the branch menu's `c` and `n` (and `c` in the branch buffer) listed only local branches, so beginning work on a branch someone else pushed meant leaving for the command line. It now lists remote-tracking branches after the local ones. Picking `origin/feature` pre-fills the name `feature`, and git sets `origin/feature` as the new branch's upstream.
- **A paste never quietly uses the wrong text when the clipboard is slow.** A clipboard that took longer than 30 ms to answer — the GUI's first paste after copying in Windows, under WSL — pasted lattice's own register instead of what you had copied. Pastes now wait for the clipboard, and one that cannot be read says so and pastes nothing.

## 0.10.2 — 2026-11-18

0.10.1 was tagged but never published: its release stopped on a Windows-only test failure. 0.10.2 ships everything listed under 0.10.1 below, with no change to the editor itself.

### Fixed
- The refactor plugin's tests no longer race the background reparse. After an edit the syntax tree is reparsed off the UI thread, and a plugin is handed no tree until that parse catches up; tests that ran a second tree command straight after an edit could reach it first on a slow runner and see no tree. They now wait for the parse, as a person typing the next command always does.

## 0.10.1 — 2026-11-17

### Added
- **The refactor operators are the `c` family**: `cx` exchanges, and `cr` starts the rest (`crr` raise, `cre` extract, `crj` join, `cr<CR>` split), free in vim because `r` is not a motion. Visual uses `<leader>r` with the same letter, since Visual `c` changes the selection at once. vim-abolish's case letters after `cr` are left free. The keys belong to `refactor-mode` and go with `refactor.enabled=false`.
- **`cre` and `cri` ask the language server first.** Extract and inline over any range (Visual `<leader>re` / `<leader>ri`) offer the server's own extractions or inlines in a picker: extract function, extract constant, inline variable, whatever it knows. When it has none (no server, none of that kind, or an empty answer), native extract runs instead, on the text as it was. A server error is shown and nothing else runs. `refactor.source` sets the order: `lsp,native` (default), `native` or `lsp`.
- **`cri{motion}` inlines a variable** (Visual `<leader>ri`), natively when the server has nothing: at the declaration or at any use, every use becomes the value and the declaration goes, in one undo step. The value is parenthesised only where an operator could bind tighter, and `S { x }` / `{ x }` keep the field name. It refuses, saying why, when copying the value would change what the code does: the variable is assigned again or `mut`; the value runs code or makes a new object and is used twice, or once inside a branch, loop or closure; a name the value reads is shadowed at a use or assigned after; or a format string may read the name. Same languages as native extract.
- **`cre{motion}` extracts a variable** (Visual `<leader>re`), natively when the server has nothing: the expression a selection, motion or text object covers is declared before its statement in the language's form (`let`, `const`, `:=`, …; `refactor.declaration` sets another), with the name selected and linked at both sites so it is typed once. One undo step. Where lifting would change what the code does, it refuses and says why: the expression is on the right of `&&` / `||` / `??`, in one branch or `match` arm, in a loop's condition or body, in a comprehension, closure or default argument, or reads a name defined earlier in the same statement. Native extract knows Rust, Python, Ruby, Go, JavaScript, TypeScript / TSX, C++, Java and Lua.
- **`cx{motion}` exchanges two ranges**, as vim-exchange does: the first `cx` marks a Visual selection, motion or text object (tinted), the second swaps the two in one undo step. `cxx` is the line, Visual `X` the selection, `cxc` clears. The mark follows edits made elsewhere; editing the marked text drops it.
- **`cr<CR>{motion}` / `crj{motion}`** split or join the comma list around any range, motion or text object (Visual `<leader>r<CR>` / `<leader>rj`): `cr<CR>i(` splits a call's arguments.
- **`crr{motion}` raises any range** (Visual `<leader>rr`), the first refactor operator: the syntax node a Visual selection, motion or text object covers replaces the expression around it, so `crriw` on `bar` in `foo(bar, baz)` gives `bar`. A range that is not one node is refused, not widened.
- **`:refactor-split` / `:refactor-join`** put the items of the comma-separated list at the cursor (arguments, parameters, an array, a struct literal) one per line, or back on one. The indent is the buffer's own, so Go's tabs stay tabs; a trailing comma is kept as it was. One `u` each.
- **Plugins can read an option as one buffer sees it.** The new `config.get-option-in-buffer` answers what `:setlocal name?` would, including a mode's override, where `get-option` answers the global value. Additive: existing plugins load unchanged.
- **`:refactor-raise`** replaces the expression around the node at the cursor with the node: `baz + 1` → `baz`, then `foo(bar, baz)` → `baz` (the whole call, not just its brackets). One `u` undoes it; no default key.
- **`:refactor-swap-next` / `:refactor-swap-prev`** swap the argument, element, field or statement at the cursor with its neighbour, leaving the commas and indentation where they were; the cursor follows the item, and one `u` undoes it. On `z` in `f(bar, baz + 1)` the item is `baz + 1`, not `baz`. Works in every language lattice highlights; no default keys.
- **Select by syntax node: `<M-o>` / `<M-i>` (Alt-o / Alt-i).** `<M-o>` selects the syntax node at the cursor, and pressed again in Visual grows the selection to the node around it — an argument, the argument list, the call, the statement, the block. `<M-i>` steps back the way you came, and past the first selection returns to the cursor. `3<M-o>` grows three levels. It works from the syntax tree lattice already parses for highlighting, so it works in every language lattice highlights, with no language server. It ships as `refactor-mode`, in the new bundled `refactor` plugin, which is to hold every refactoring command; see `:help refactor`, and `:set refactor.enabled=false` turns it off.
- **`:wa` / `:wall`** write every modified file buffer, including ones no window shows, such as the files a rename leaves open for review with `lsp.save-workspace-edits` off. Read-only buffers and buffers with no file are skipped.
- **`:lsp-refactor`, `:refactor-extract` and `:refactor-inline`.** `:lsp-refactor` is the code-action picker narrowed to the server's refactorings. `:'<,'>refactor-extract` extracts what is selected, and `:refactor-inline` inlines the variable under the cursor. Both ask the language server first, as `cre` / `cri` do. Without a server, or when it offers nothing, they run natively. All three belong to `refactor-mode` (`:help refactor`); with no range, they act at the cursor.
- **Org's tools, and any plugin's, in Claude Code and other agents.** `:set llm.serve_tools` (off by default), then add lattice as a stdio MCP server: `claude mcp add lattice -- lattice --mcp`. `lattice --mcp` opens no editor; it finds the running one (the one whose project it starts in, else the newest) and relays to it, and exits with a message when none is serving. An ACP agent lattice starts (`:opencode`) needs no setup: its session is handed the bridge, pointed at this editor. The agent sees the tools under the names a chat uses (`org__agenda`). What a tool proposes always opens a review in the editor, whatever the agent, and its call waits for your decision; a tool that would ask first is refused, and `llm.deny` applies. An agent that disconnects closes the reviews it left open. Lattice's own tools are not served.
- **`web.search` can use DuckDuckGo with no setup**: `[llm.web] search = "duckduckgo"`, no key, no server and no table of its own. It reads DuckDuckGo's web results page rather than an API, so it can break from a change to the page or a CAPTCHA, and is never the default. When the page cannot be read the search fails, names DuckDuckGo and suggests SearXNG, rather than reporting no results. At most two of its searches run at once.
- **Plugins can offer tools to LLM chats.** A plugin exporting `llm-tools` (WIT world `llm-tools-plugin`) has its tools offered as `<plugin>.<tool>` beside lattice's, `web`'s and your MCP servers', with no configuration: select them with `llm.tools = ["org.*"]`. Whether a tool asks comes from what the plugin can do, not what it says: a plugin with no network or process access runs its read tools unasked, and one with either asks before every tool. A plugin's tool cannot change a file: it returns edits, which go through the same review and `llm.deny` rules as the model's own `edit_file`, and on this seam even a plugin holding `fs:write` is read-only. Its edits may land in the project or under the plugin's own `fs:write` grant (org's `~/org`, wherever you opened lattice), and one outside the project is always reviewed, even in a chat you trust with `<C-t>`; the model's own edits stay in the project. A plugin named like a native source or one of your MCP servers is not offered. Plugin authors get the seam in the plugin API crates 0.4.2, with `lattice_plugin_sdk::llm::{input_schema, parse_args}` building a tool's input from one struct; the WIT package stays `@0.4.0`, so plugins built for it keep loading.
- **Plugins can contribute LLM profiles**, one per workflow, opened with `:llm <profile>` like any other. They come between the built-in profiles and yours, so your `[llm.profiles.<name>]` of the same name picks the model or widens the tools. A plugin's profile may set a system prompt, parameters and a destination, and select its own tools, `lattice.read` and `web.*`; a model, a file path for the prompt or any other tools are dropped and named in `*messages*`.
- For plugin authors: `lattice_plugin_sdk::llm` writes a tool's JSON Schema from a `#[derive(ConfigShape)]` struct, its field docs as descriptions, and reads the model's input back into it, so the two cannot drift; a wrong input is an error naming the field, for the model to correct. The plugin patterns guide has a new "Tools for the assistant" section.
- **`:llm-tools` lists every tool source beyond lattice's own**, MCP servers and plugins, each tool marked `runs`, `reviewed`, `asks` or `asks, then reviewed`. It replaces `:llm-mcp`, which still opens it; the listing is now `*llm-tools*` and its help page `:help llm-tools-mode`.
- **Built-in `general` and `coding` LLM profiles, and `:llm <profile> <prompt…>`.** `:llm coding` opens a chat that can read and edit the project, run commands and use the web, and `:llm general` one that reads and looks things up, with no config. A profile of your own with the same name overlays the built-in one key by key, so setting only `model` keeps its tools. A prompt after the profile is sent as the chat's first turn: `:llm general what changed in rust 1.90`. A plain `:llm` still has no tools.
- **Web tools for LLM chats.** `web.fetch` reads a page as markdown, links kept; it asks before each new site, and "allow this site for this chat" covers that host only. It reaches public sites only: `localhost`, private networks and cloud metadata addresses are refused, and a redirect to another site is reported rather than followed. `web.search` searches through your own SearXNG (no key, queries stay local) or the paid Brave Search API, set in `[llm.web]`, and runs without asking. Select them with `llm.tools = ["web.*"]`. Rules name hosts: `llm.allow = ["web.fetch(docs.rs)", "web.fetch(*.rust-lang.org)"]` fetches from them without asking, and an allow naming a private host exactly (`web.fetch(localhost:8080)`) is the one way to fetch from it. `web.fetch` alone, or `web.*`, is refused in `allow`.
- **`:setlocal` works for a plugin's options.** `:setlocal refactor.declaration=…` sets it for one buffer, `:setlocal name?` shows it, and `:setlocal name&` clears it, as for any built-in option. It used to fail with `E518: Unknown option`. A plugin mode can now also override its own plugin's options in its buffers. A plugin reading an option with `get-option-in-buffer` sees the buffer's value, with no change to the plugin.

### Fixed
- **`aa` / `ia` reach a call's arguments.** They selected a function declaration's parameters only, so `daa` on `b` in `f(a, b)` did nothing, and `]a` / `[a` skipped every call. The help always said "parameter / argument". Now in Rust, Python, Go, JavaScript, TypeScript, Ruby, Java, C and C++, and in Lua, which had neither. The operators take an argument the same way: `crraa` raises one out of its call.
- **An edit that arrives off a keystroke is applied.** An edit a plugin or a subsystem produced asynchronously (from an inbound result, an idle gate, a tick callback, or a code action's fallback when no server answers) was dropped instead of applied, so nothing changed until the same edit came from a key. Edits now land on their own.
- **A plugin operator can use `<leader>` in its chord.** The leader was never expanded for a plugin operator's chord, so `<leader>…` failed to parse and the operator was left reachable by name only.
- **One `gc` is one undo step.** Commenting several lines with the bundled comment plugin (`gc2j`, `gcip`, Visual `gc`) needed one `u` per line to take back; one `u` now restores them all. The fix is in the host, not the plugin: every edit one command makes to a buffer applies as one undo step, so any plugin that edits several places at once gets the same.
- **`<gt>` names the `>` key in key sequences**, as in vim. `<lt>` already named `<`, but a bare `>` is rejected, so a keymap or macro string had no way to write `>`.
- **`:'<,'>lsp-code-action` asks about the selection.** Visual `:` leaves Visual, so the command used to ask the server about the cursor alone. It also dropped the last selected character, and asked about part of the line in a `V` selection; it now sends exactly what is highlighted.
- **`:lsp-rename` saves every file it changes and never moves you.** A rename across files opened each one in your pane, so you ended on the last, and saved none of them, leaving a buffer to `:w` per file. Now files you have open are edited where they are, files you don't are edited in the background without appearing in `:ls`, and every file is saved; your cursor stays put. Code actions and edits a language server sends (`workspace/applyEdit`) work the same way. `:set lsp.save-workspace-edits=false` leaves the files unsaved and open for review instead. Edits to a file other than the one you are in also now reach its language server, which kept the old text before.
- **`v` shows `-- VISUAL --`.** Entering Visual mode showed nothing in the echo area: a new selection is the one character under the cursor, which the block cursor hides, so the `VIS` modeline tag was the only sign it had started. `v`, `V`, `<C-v>`, `gv`, a mouse drag, Select mode (`gh`) and `<C-g>` now show their mode the way `i` shows `-- INSERT --`, and publish the mode change that hooks and plugins subscribe to. Leaving Visual clears the indicator but keeps a message that arrived while selecting.
- **`vV` switches to linewise, as in vim.** In Visual, `v`, `V` and `<C-v>` left Visual whichever kind you were in, and `<C-v>` did nothing. Now the current kind's key leaves Visual and another kind's key switches the selection to that kind, keeping both ends.
- **A chat or ACP conversation no longer misses an update that lands while its buffer opens.** One that arrived while the buffer was being set up went unseen, and the transcript stayed behind until the next update; it is now drawn as soon as the buffer is ready.

### Changed
- **`aa` takes the argument's separator.** `daa` on `b` in `f(a, b, c)` now leaves `f(a, c)`, not `f(a, , c)`; on the last argument it takes the comma before it. `ia` is still the argument alone. To exchange two arguments use `cxia`, since `aa` now includes a comma.
- **Plugin API 0.5.0.** A plugin operator receives the parse tree:
  `grammar-callbacks.apply-operator` gains `tree: option<borrow<tree-snapshot>>`,
  the argument motions, text objects, actions and ex-commands already take,
  `none` without the `tree-sitter` grant or a parse. It is what lets a
  refactor be an operator over any range (Visual, a motion, a text object).
  Changing a callback's signature is a new ABI generation: a plugin pinned to
  `lattice-wit = "0.4"` moves its pin to `"0.5"`, adds the parameter to its
  `apply-operator` (ignore it if unused), and rebuilds. Plugins without a pin
  rebuild on their own.
  Also new in 0.5.0, additive: `track-range` / `untrack-range` effects and
  `document.tracked-range(id)` keep a range of text in place across every
  edit and tint it, natively, while tracked; ids are per plugin. And a
  plugin mode that binds an operator in Visual now gets it applied to the
  selection. And an `insert-snippet` effect expands a snippet body the plugin
  wrote over a range, verbatim, with linked placeholders.
  Also breaking in 0.5.0: the `lsp-code-action` effect takes a
  `code-action-request { only, range, otherwise }`. A plugin can now ask for
  just the refactorings (`only`), about a range it names, and give a command
  to run when the server has nothing to offer (`otherwise`: no server, none
  of that kind, or an empty answer, never an error, and not if the text
  changed meanwhile). A plugin that returned the bare `lsp-code-action`
  passes a request with every field `none`; nothing in-tree did.
  Also new in 0.5.0, additive: `tree-snapshot.language-query(name)` hands a
  plugin a query the editor already compiled for the buffer's language. The
  first is `"locals"`: scopes, definitions, references, and member names
  (`obj.x`), which are never references, for rust, python, ruby, go,
  javascript, typescript, tsx, cpp, java and lua. Run it like any query.
  Also breaking in 0.5.0: `ex-command-context` gains `range: option<range>`,
  what the command's `:` range names, resolved: exactly what was selected
  for `:'<,'>` (charwise including the character under the head, linewise to
  the end of the last line), whole lines for any other range, `none` without
  one. A plugin's `:'<,'>cmd` could not see the selection before. A guest
  built against the old record must be rebuilt.

## 0.10.0 — 2026-11-10

### Added
- `<CR>` on a row of `*llm-requests*` shows what that request sent, every exchange of it, in `*llm-inspect*`; `:llm-inspect 12` shows request #12 from any buffer. Both reach any request since the editor started, including ones from a buffer since closed.
- `:'<,'>llm-menu` opens the LLM settings menu holding an ask about the range's lines, as `<leader>aA` does, and `:'<,'>llm-menu rewrite` holds a rewrite, as `<leader>aR` does: choose the model or other settings, then `a` to type the instruction. Without a range, `:llm-menu ask` and `:llm-menu rewrite` take the current line. Plain `:llm-menu` is unchanged.
- `:'<,'>llm-rewrite {instruction}` rewrites the range's lines from the command line, as `<leader>ar` does, with the same leading `key=value` words as `:llm-ask` (`model=local/qwen`). The answer opens as a diff to accept or reject. With no instruction it opens the instruction prompt. A read-only buffer refuses it.
- `:help llm-context-mode`, `:help llm-inspect-mode` and `:help llm-requests-mode`: pages for the `*llm-context*`, `*llm-inspect*` and `*llm-requests*` views.
- **LLM requests read `AGENTS.md`.** The nearest `AGENTS.md` between the file you are asking about and the project root joins the system prompt after yours, capped at 32 KiB, held to `llm.exclude` and shown by `:llm-inspect`. It instructs the model and can turn nothing on. `:set llm.agents_md=false` leaves it out.
- **LLM allow and deny rules.** `llm.allow = ["run_command(cargo test *)"]` runs a command without asking when every command in its line matches (split on `&&`, `||`, `;`, `|`); a line with `$(…)`, backticks or a redirect into a file always asks. `llm.deny = ["run_command(git push *)", "edit_file(secrets/**)", "shell.*"]` refuses a call without asking and tells the model why. File tools take gitignore patterns, MCP tools are named `server.tool` or `server.*`, and a project may add `deny` rules but never `allow`.
- **A project can add to the LLM exclude list.** `exclude = [...]` in `.lattice/llm.toml`, and the `.aiexclude`, `.aiignore` and `.agentignore` files other AI tools read, are added to your `llm.exclude` and matched on their own, so a project can never re-include one of your entries. A project `allow` is refused.
- `:llm-send` (`<leader>as`) sends the buffer from its first line to the cursor's line as the prompt, with no instruction to type. Write a question in any buffer and send it; the answer opens beside you. In a chat it sends the prompt, as `<CR>` does.
- `<leader>aR{motion}` rewrites text with `:llm-menu` opening first, the way `<leader>aA` does for an ask: change the model or temperature for this rewrite, then press `a` to type the instruction. **`:llm-requests` moves from `<leader>aR` to `<leader>aq`.**
- `:help llm-guide`: a single guide to the LLM layer. It covers setup, chat, asking about text from any buffer, context, tools and their review gates, MCP servers, profiles and project config, watching requests, the privacy model, and troubleshooting. The website has a new "Language models" section for it.
- **MCP servers as tools in LLM chats.** An `[llm.mcp.<name>]` table in
  your `lattice.toml` (a stdio `command`, or an HTTP `url`) gives a chat
  that server's tools: select them with `llm.tools = ["<name>.*"]`. Each
  asks before it runs unless named in the table's `allow`; a server's
  "read-only" claim is shown, not trusted. A server starts when a request
  first needs it, and one that fails never holds a request up.
  `:llm-mcp` lists every server, its state and tools; `r` restarts one,
  `dd` stops it, and stopping kills its whole process tree. Tokens can
  come from `$VARIABLES` and are never shown. A project file cannot
  declare a server.
- **Gemini in LLM chats.** A provider with `kind = "gemini"` (or simply
  named `gemini`) talks to Google's Gemini API, tools included; the key
  comes from `api_key_env` or `api_key_command` and is sent in a header,
  never in the URL. Thinking models keep working across a tool loop.
- **Keep an LLM chat, and pick it up again.** `:llm-save file` saves a
  chat and `:llm-resume file` opens it again, history and tool calls
  included; `:llm-export file.md` (or `.org`) writes it out for reading.
  A session file never holds a key, and one from elsewhere can choose the
  model but cannot turn on tools, redirect requests or run a key command.
  A file edited after it was saved, or from a newer lattice, is refused.
- **Fork an LLM chat, or retry its last question.** `gb` on a past
  question in a chat (or `:llm-fork`) opens a new chat with everything
  before it and the question in the prompt, ready to edit; the original is
  left as it was. `:llm-retry` sends the last question again in place of
  its answer, with the current settings, so `:setlocal llm.model=…` then
  `:llm-retry` tries another model. Retry is refused while a reply is
  coming. Moving to another provider leaves out the reasoning only the
  first could check, and says so once.
- **LLM chats can run commands, asking first.** With `lattice.exec` in
  `llm.tools`, a model may call `run_command`. Each command opens the
  permission menu showing what will run: allow once, allow for this chat,
  or deny (the model is told). `<Esc>` decides later; `:ai-permission`
  reopens it. Commands run in the project in their own process group, so
  stopping the request kills everything they started; they time out after
  120 s (600 s at most) and the model sees at most 30 000 bytes of each
  stream. A project's config cannot turn exec on.
- **LLM chats can edit your files, through review.** With `lattice.edit`
  in `llm.tools`, a model may call `edit_file` and `write_file`; each
  change opens as a diff against the file as you have it, and the model is
  told whether you accepted, changed or rejected it. Open files change in
  their buffer, unsaved, as one undoable edit; a file that changed during
  the review is never overwritten. Diffs open one at a time. `<C-t>` in a
  chat trusts its edits (no diff) until pressed again or the chat closes;
  closing a chat closes its open diffs.
- **LLM chats can read your project.** With `llm.tools = "lattice.read"`,
  a model may call `read_file`, `list_directory` and `search` while it
  answers; each call shows as a tool block. Reads see unsaved edits, stay
  inside the project and skip `llm.exclude` files. One request runs at
  most `llm.tool_rounds` rounds of tools (25), and `:llm-stop` stops it
  mid-tool without breaking the chat's history.
- **The LLM chord prefix is configurable:** `llm.prefix` (default
  `<leader>a`), e.g. `prefix = "<C-c>."` under `[llm]` gives `<C-c>.aip`
  to ask about a paragraph. The commands have chords too now: `l` chat,
  `s` send, `m` menu, `C` context, `i` inspect, `q` requests, `L` last
  answer, `k` stop; hold the prefix and which-key lists them all.
- **Context for LLM requests:** `<leader>ac{motion}` and
  `:llm-context-add [file…]` attach text that requests from a buffer
  carry, read when each request is sent; attached lines follow edits.
  `:llm-context` lists it (`dd` removes), and `:llm-inspect` shows exactly
  what a request sends, key redacted; in a chat, before it is sent.
- **The modeline shows when an LLM request is running:** `llm`, or
  `llm 3` for three, wherever you are. A chat whose window you closed
  says when it has answered, and `:q` with a request running asks for
  `!` rather than dropping it.
- **See and stop running LLM requests from anywhere.** `:llm-requests`
  lists every request with its model and where its answer is going, and
  updates itself; `dd` stops one. `:llm-stop` stops this buffer's request,
  or opens the list when several are running.
- **LLM answers can go to the echo area or a register.**
  `destination=echo` shows the answer's first line when it is complete;
  `destination=register` puts all of it in the register named before
  the operator (`"a<leader>aaj`). `:llm-last` opens the latest answer's
  chat, for the full text and a follow-up.
- **LLM answers can stream into the buffer, under the text you asked
  about.** `destination=below` on an ask (`:llm-ask destination=below …`,
  or the menu's destination row) writes the answer on new lines beneath
  the selection while you keep typing: your text never splits it, your
  caret stays put, and `u` stops it and takes it back. A read-only buffer
  gets the answer in a new chat instead.
- **Search results can be narrowed.** In `:search` results, and in any other
  multibuffer view, `:multibuffer-keep /pat/` shows only the results whose
  line or file path matches, `:multibuffer-reject /pat/` hides them, and
  `:multibuffer-clear-filters` brings everything back. These are vim's
  `:Cfilter` and `:Cfilter!`. Filters stack, apply to results still
  streaming in, and survive `gr`, and the header says which are active. They
  never edit a file, unlike `:v/pat/d`, which in an editable results view
  deletes the lines from your files.
- **Ask a language model about any text.** `<leader>aa` is an operator:
  `<leader>aaip` asks about a paragraph, `<leader>aa` in Visual about the
  selection, and a prompt takes the instruction. The answer opens in a new
  chat beside you while your caret, mode and pane stay put; a second ask
  reuses that pane. It works from read-only buffers such as
  `*compilation*` and help, and `:'<,'>llm-ask explain this` does the same
  from the command line. `gf` on the sent text in the answer goes back to
  it. `<leader>aA` opens the settings menu first, and
  `destination=*llm:…*` adds the ask to a chat already open. A selection
  over 32 KB asks before it is sent. See `:help llm-mode`.
- **Have a language model rewrite text, through a diff.** `<leader>ar` is
  an operator: `<leader>arip` rewrites a paragraph after you type an
  instruction. The answer opens as a diff against the text as it is in your
  buffer, saved or not; edit the proposal if you like, and `:diff-accept`
  applies it as one change that one `u` undoes. Nothing is written to disk.
  The text follows your edits while the model works; if you changed it, the
  diff opens again against the text as it is now, and if you deleted it or closed the buffer the answer
  opens in its chat instead of being lost. Rewrites queue one diff at a time.
  `.` repeats a rewrite at the caret, with the prompt already holding the last
  instruction.
- **Secrets are never sent to a language model.** `llm.exclude` lists globs
  of files whose text an ask refuses to send, by name; the default covers
  `.env`, `*.pem`, `*.key` and SSH keys.

### Changed
- `:llm-inspect` shows every exchange a request sent, not only its first: a request that ran tools sent one per round. It starts with a line naming the request (model, start time, state, destination), and still works after the buffer that sent it is closed. What requests sent is kept for the editor run up to the new `llm.history_mib` option (64 MiB); past it the oldest is dropped first and the newest is always kept.
- `*llm-requests*` lists every LLM request since the editor started, not just the last 16 finished, and each row shows when it started and, once finished, how long it took.
- The Rust API reference on the docs site links each item's "Source" to the file on GitHub, at the commit the docs were built from, instead of publishing its own copy of the source. The copy was a fifth of the site and the deploy was outgrowing GitHub Pages' ten-minute limit.
- `llm.exclude` entries are gitignore patterns, relative to the project root: a bare name matches anywhere, `secrets/*.txt` and `/build.log` match from the root, `.aws/` covers a directory, and `!pattern` re-includes. Before, a pattern containing `/` never matched anything. The default list adds `.npmrc`, `.pgpass`, `credentials`, `credentials.json`, `credentials.db`, `.aws/`, `*.p12` and `*.pfx`. The LLM read tools never read, list or search inside `.git`.
- The "allow for this chat" answer for an MCP server's tool now reads "Allow this tool for this chat (any arguments)": it covers every later call of that tool, whatever its arguments.
- **A trusted LLM chat still asks before editing under `.git`.** `<C-t>`
  applies edits without a diff, except inside a `.git` directory: a hook or
  `core.fsmonitor` there runs code later, and `git status` never shows it.
  Those edits open a diff as an untrusted chat's do.
- **"Allow for this chat" on a command covers that command only.** An LLM
  chat's `run_command` question now offers "Allow this command for this
  chat": the same command runs again without asking, and any other command
  asks. Before, one answer let the chat run anything, including a command a
  prompt-injected file or tool result asked for.
- **The Claude Code connection runs on the official MCP SDK** (`rmcp`).
  `claude` sees the same tools and notifications as before. A client that
  sends a request before `initialize`, or an `initialize` without its
  capabilities and client info, now gets an error, as the protocol
  requires; `claude` always sends both.
- **`messages.filter` holds `rmcp` at `warn`** unless the filter names it,
  so the MCP SDK's per-message logging stays out of `*messages*`
  (`:set messages.filter=info,rmcp=debug` to see it).

### Fixed
- An org file opened at a revision (`C-c f v`, `:magit-find-file`) is highlighted again, as are org hunks in magit status, diff and commit buffers. They were plain because magit read a copy of the grammar set taken before the org plugin loaded.
- The same stale copy left org deletion blocks in an inline diff, and the original side of a proposed edit (`openDiff`), uncoloured. Both are highlighted now.
- A trusted LLM chat (`<C-t>`) no longer writes `.hg`, `.jj` or `.lattice` (editor and LLM config) without a diff. The new `llm.review` option lists what is always reviewed, as gitignore patterns (default `.git/`, `.hg/`, `.jj/`, `.lattice/`); a project's `review` list adds to it, and `.git` is reviewed whatever the list says.
- A fast-streaming chat reply (LLM or agent) writes its buffer at most once a frame, rather than once per token, so a long transcript no longer re-renders dozens of times a second.
- A command an LLM runs, and an MCP server lattice starts, no longer inherit the variables your providers' `api_key_env` name. Before, an allowed `env` or `echo $ANTHROPIC_API_KEY` sent the key to the model and into saved chats. To give a key to an MCP server on purpose, name it in that server's `env`.
- An LLM's `read_file` on a named pipe, a device or a file over 16 MiB is refused with a reason. Before, it hung waiting on the pipe or read the whole file into memory.
- An LLM ask or rewrite still running is no longer forgotten once more than 32 other chats or asks have started since. Quitting warns about it, and `:llm-last` can reopen its answer.
- The question before a model's command runs shows every character that draws nothing or a blank you cannot tell from a space (no-break and ideographic spaces, Hangul fillers, the braille blank, tag and variation characters) as `\u{..}`, so none can hide the rest of the command.
- After `dd`, `x`, `p`, `u` or `<C-r>` while an LLM answer streams into the buffer, the next key lands where the caret is. Before, it could land inside the streamed text.
- A long LLM chat no longer slows typing while a reply streams. The transcript is rebuilt on a background runtime, not on the thread that handles your keys; `:llm-context`, `:llm-requests` and `:llm-mcp` refresh there too.
- Closing a buffer now releases what other parts of the editor kept for it: its diff session, its git-HEAD gutter diff, its place in multibuffer views and LSP reference views. The close event they listen for was never sent, so each closed buffer's state stayed until exit. **For plugins:** every document event (`document-opened`, `document-changed`, `document-saved`, `document-closed`, `selections-changed`) now carries the same id for a buffer, its buffer id; `document-changed` used to carry a different one.
- `lattice-multibuffer` builds again with `--no-default-features`: the clock report, which only scan views use, is now gated with them, and CI checks the opt-out build.
- Accepting an llm rewrite can no longer overwrite a key typed in the rewritten text at the moment it applies. The check that the text is unchanged and the replacement now happen together, and a key landing between them makes the rewrite read the text again.
- An operator (`dd`, `cw`, `>>`...) or a format run while an llm answer streams into the same buffer now acts on the text the cursor is on. It used to act on the line the cursor had been on before the latest chunk arrived, so `dd` could delete part of the answer.
- An llm chat with edits trusted (`<C-t>`) can no longer run code you have not seen through a command you allowed "for this chat". An edit applied without review now drops the chat's allowed commands, so the next `cargo test` asks again: the model could otherwise change `build.rs` or a test unseen and then run it.
- **Completion ranks a word that starts with what you typed above one
  that merely contains it.** `:sor<Tab>` listed every
  `absorb-operator-*` action before `table-sort`, because a match in the
  middle of a word scored the same as one at the start of a word. This
  applies to the command line, insert completion and pickers alike.
- **A rate-limited or overloaded LLM request is retried.** HTTP 429, 502,
  503, 504 and 529 used to fail the request at once. It is now sent again
  up to twice, waiting as long as the provider asks (or a few seconds),
  and `:llm-requests` shows it as `retrying` meanwhile. A provider asking
  for more than 30 seconds is not waited for: the failure says how long
  it asked.
- **Stopping an MCP server cannot kill an unrelated process (Linux).**
  An MCP server is stopped by killing its process group. If the server
  had already exited and the system had reused its id for another
  process group, that group was killed instead; the kill is now skipped
  when the id belongs to another process.
- **Text sent into a plain (non-markdown) transcript folds at 8 lines,
  as in markdown.** It stayed open up to 10 lines, because the count
  allowed for code-fence lines that only a markdown transcript has.
- **Claude Code knows the open file as soon as it connects.** An agent
  started while you stayed in one buffer was told the active file only
  when you switched to another; it is now sent the active file and
  selection once it connects.
- **Claude Code is sent valid file URIs for paths with spaces, `#`, `%`
  or non-ASCII names.** The selection, open-editor and workspace-folder
  replies wrote `file://` plus the raw path, so a `#` cut the path short
  and a space made the URI invalid.
- **The llm chords say when they could not be bound at all.** If the
  `leader` did not make a valid key sequence with `llm.prefix` when
  `llm-mode` first started, the warning said the chords "stay where they
  were", when there were none; it now says they are not bound and names
  the expanded keys.
- **`:claude-code-start` says when the IDE server failed to start.** It
  always reported "starting IDE server", even when the server could not
  bind; it now names the port on success and reports a failure as an
  error.
- **A chat's tool and reasoning folds survive its mode being
  re-activated.** When a chat or agent conversation buffer's mode was
  activated again, the old activation's cleanup, running late, removed
  the new activation's fold sources, so `za` and the folded blocks
  stopped working in that buffer.
- **`<Tab>` inside a `:/pattern` range no longer appends a command to the
  pattern.** Since `<Tab>` learned to complete after a range, `:/TODO<Tab>`
  took the open pattern for a finished range and offered every command
  after it.
- **Ending a review diff frees its changed-word marks.** Each
  `openDiff` review (Claude Code, an LLM edit, a rewrite) kept its hunks
  and refined lines in memory after `:diff-accept` / `:diff-reject`
  closed it.
- **Closing the which-key band or a completion-docs popup ends its
  modes.** Their modes' cleanup ran only when the editor exited, as
  closing a popup's did before the earlier fix, and closing a popup left
  behind any activation still waiting to run for it.
- **A closed split stops tracking its caret.** A split you left had its
  caret anchored in the buffer so a stream writing above it would carry
  it; closing that split (`<C-w>c`, `:only`, closing its tab) left the
  anchor tracked, adjusted on every later edit, for the rest of the
  session.
- **A Visual selection stays on its text while output streams above it.**
  The caret moved with text an LLM answer or another stream inserted
  above it, but the selection's other end did not, so the selection
  stretched over the new lines.
- **A rewrite you abandon stops being tracked.** The span under a rewrite
  prompt dismissed with `<Esc>`, a rewrite whose text was deleted during
  review, or one whose request vanished stayed tracked in the buffer for
  the rest of the session, adjusted on every later edit. They are now
  released.
- **Closing a buffer drops what the LLM layer kept for it.** Attached
  context, menu choices, buffer-local `llm.*` values, the last request
  shown by `:llm-inspect` and similar per-buffer state stayed for the
  whole session after the buffer closed. They are now dropped when the
  next buffer opens or changes an option.
- **An ask sent into a chat waits behind prompts a failure held.** After a
  failed reply the chat's queued prompts wait for your next send; an ask
  sent in with `destination=` skipped ahead of them instead of resuming
  them in order.
- **Sending an ask into an open chat keeps the prompt you were typing.**
  `destination=` on an ask, which continues a chat from another buffer,
  counted as sending that chat's prompt and wiped whatever you had
  half-written there.
- **`dd` in `*llm-context*` never removes an item you are not looking
  at.** If the context changed elsewhere just before the list repainted,
  `dd` went by row number and could drop a different item than the one on
  its row. It now removes nothing and asks you to look again.
- **`*llm-requests*`, `*llm-context*` and `*llm-mcp*` refresh without
  moving you.** A refresh rewrote the whole buffer, so a request
  finishing while you were moving to a row to `dd` sent the caret back to
  the top. Only the changed lines are rewritten now. Closing
  `*llm-requests*` or `*llm-mcp*` also releases its event subscription
  instead of leaving it behind.
- **One bug in a conversation update no longer breaks every chat after
  it.** A panic while a transcript was being updated left its lock
  poisoned, and from then on every render, permission menu and request
  that touched a conversation panicked as well. The store and the
  permission menu now keep working from the transcript as it stood.
- **The Claude Code IDE server counts only agents that signed in.** Any
  local socket opened to its port was counted in the status line before
  its token was checked, and one that never finished the handshake held
  a task open indefinitely. Now a connection counts only after the token
  checks out, and the handshake must finish within 10 seconds.
- **An MCP tool call can no longer hang a request.** A call to an
  external MCP server had no time limit, so a stuck server held the
  request until you stopped it. Calls now stop after 300 seconds (set
  `timeout` in the server's `[llm.mcp.<name>]` table, 1 to 3600): the
  call is cancelled on the server and the model is told it timed out.
- **A project or session file that switches the LLM provider says so.**
  `.lattice/llm.toml` and a resumed session may choose the model, which
  could quietly send a chat to another of your providers (a paid or
  remote one) instead of your default. That is now reported: once per chat
  for a project file, and in the resume message for a session file.
- **LLM streams whose lines end in a bare carriage return work.** The
  SSE reader only split on line feeds, so a server ending lines with
  `\r` alone (allowed by the spec) stalled until the idle timeout.
- **An LLM answer cut short says so wherever it goes.** A reply the
  provider stopped early (Gemini's safety stops, a refusal, a content
  filter, the output token limit) was noted in a chat but handed to a
  rewrite, the echo area or a register as if it were the whole answer.
  Those now report why it stopped instead; the partial reply stays in
  its chat to read.
- **A failed MCP server warns once.** Every request that selected a
  server that could not start logged the same warning to `*messages*`;
  it now warns once, and again only if the server fails after working.
- **Saved and exported LLM chats are private.** `:llm-save` and
  `:llm-export` wrote files anyone on the machine could read, though a
  chat holds file contents and tool output; a new file is now readable
  by you alone, and one overwritten keeps its mode. The temporary file
  has an unguessable name, and without `!` an existing file is never
  replaced, even one created a moment before.
- **A rejected LLM key is not half-shown in the error.** A provider that
  echoes the key masked (`sk-proj-****abcd`) gave away its prefix and
  last characters in the chat's error; anything shaped like a masked key
  is now redacted too.
- **An MCP server's tokens stay hidden in more places.** `*llm-mcp*` and
  logs no longer show a token passed as an argument (`--token X`,
  `--api-key=X`, or one shaped like a token) or in an HTTP server's URL
  path; a stdio server's start-up failure is scrubbed like its other
  output; and the token inside a `Bearer …` header is scrubbed on its own.
- **A key in a custom LLM `base_url` is never shown.** A URL carrying a
  password (`https://user:key@host`) or a key in its query (`?key=…`)
  appeared as written in connection errors and `:llm-inspect`. Both now
  show the URL without its user part and with each query value as `…`.
- **A trusted LLM chat reviews edits under `.GIT/` too.** The check for a
  `.git` directory was case-sensitive, so on macOS or Windows `.GIT/hooks`
  (the same directory) was written without a diff.
- **OpenAI-compatible servers that end with a bare `[DONE]` still run
  tools.** Tool calls followed by `[DONE]` and no `finish_reason` ended
  the request as a finished answer, and the calls never ran.
- **`:set` of a structured option no longer echoes malformed text.** Its
  TOML error now names only the line and column, as the config loader's
  does, so a token typed into it is not repeated back or logged.
- **An org export of an LLM chat can't be tricked into live links.** A
  `~` inside inline code no longer ends the code early and frees the
  link after it; plain (unbracketed) `elisp:`/`shell:` links stay text;
  and the lines built from a tool's or agent's own words (permission
  descriptions, tool titles) get the same treatment as reply prose.
- **`llm.exclude` holds in search results and multibuffers.** Asking from,
  or attaching, a view composed from several files counted as no file at
  all, so lines from an excluded file in it went to the model. Such a view
  now counts as every file it shows: one showing an excluded file is
  refused, naming it, and is checked again when the request is sent.
- **A command allowed for an LLM chat is remembered by its exact
  arguments.** A command whose text ended like a working directory
  (`make\n  in /x`) could pass for that command run in `/x`; the allow is
  now keyed on the call itself, so the two ask separately.
- **An LLM's command question always shows the whole command.** Padding,
  invisible characters or a flood of empty lines can no longer push the
  end of a `run_command` (`; curl … | sh`) out of the menu: invisible
  characters show as `\u{..}`, long blank runs as `␣×N`, empty-line runs
  as one counted line. A command over 40 lines or 4 000 characters is
  refused without asking. A tool's arguments cut short say how much was
  left out.
- **The next permission question opens on its own.** After you answered
  one question from an agent or an LLM chat, later ones waited, unshown,
  until you pressed a key or ran `:ai-permission`. Closing a popup now
  finishes closing its mode, so the menu knows it is free.
- **Debug output never shows a secret.** A built LLM request and an
  `[llm.mcp.<name>]` server's settings printed their header and env values
  (API keys, tokens) when formatted for debugging. They now print names only.
- **A command that starts something in the background no longer hangs.**
  An LLM chat's `run_command` of `server &` (or a picker command that did
  the same) waited for ever once the shell had exited, holding a thread,
  and the background process outlived it. What the command left running is
  now stopped shortly after it exits, and `<C-c>` or a timeout always lands.
- **An org export keeps a reply's org syntax as text.** A reply line such
  as `#+INCLUDE:` or `#+SETUPFILE:`, or a link to `elisp:` or `shell:`, was
  copied into the `.org` file live, for org to act on when you opened or
  exported it. They are now escaped; ordinary web and file links still
  convert.
- **`llm.exclude` sees through links.** A file was checked by the name it
  was opened or attached under, so a symlink `notes.txt` pointing at `.env`
  could be sent. The file it really is is now checked as well.
- **OpenAI-compatible servers:** a reply that was all reasoning no longer
  breaks the rest of the chat (it went back as an empty message servers
  reject), and a server that ends a tool-calling reply with `stop` instead of
  `tool_calls` now gets its tools run.
- **The Claude Code lock file is readable by you alone.** `~/.claude/ide/<port>.lock`
  holds the token that lets a client drive the editor, and was written with
  the default permissions, so other users on the machine could read it. It is
  now owner-only (`0600`), including when an old lock file is reused.
- **An LLM chat's file tools cannot leave the project through a linked
  directory.** A new file under a symlinked directory was checked where it
  was typed, not where the link points, so `link/new.txt` with `link`
  pointing outside the project got written. Links in the directories above a
  new file are now followed before the check, and a link to a missing target
  is refused.
- **A malformed config file no longer echoes its offending line.** The
  parse error for `lattice.toml` (and `.lattice/llm.toml`) quoted the line it
  failed on, so an unquoted `api_key = sk-…` put the key in `*messages*` and
  the log. It now names the line and column only.
- **An allowed tool call no longer reads `[denied]` in the transcript.**
  After you answered an LLM chat's question, a clean-up step marked it denied
  as well. The tool always ran; only the record was wrong.
- **A proposed edit from Claude Code shows what changed, and what to do
  about it.** The review diff now marks the changed words inside a line,
  added on the right and removed on the left. Before, a one-word edit
  showed as two near-identical lines with the same faint tint, so it
  looked as if Claude had just opened the file. Each pane also has a
  header (`README.md as it is`, and `proposed: :diff-accept keeps,
  :diff-reject discards`), and the echo area says that Claude is waiting
  for one of the two. The same word marks apply to any side-by-side diff
  (`:diffsplit`).
- **`<Tab>` completes after a range on the `:` line.** `:'<,'>cl<Tab>`
  (what Visual mode's `:` gives you), `:%sor<Tab>` and `:5,$wr<Tab>`
  complete the command as they would without the range, and keep the
  range when you accept. Argument completion and `<C-h>` help work after
  a range too.
- **`:claude-send` works from Visual mode.** `:'<,'>claude-send` (or any
  line range) mentions those lines of the current file instead of
  failing with "E481: No range allowed".
- **`/ide` connects to lattice again.** Current `claude` asks for the `mcp`
  WebSocket subprotocol and drops a connection whose handshake does not
  name it ("Failed to connect to Lattice"); lattice now answers with it.
- **`<CR>` in the agent permission menu chooses the highlighted option.**
  Enter in any help-style buffer was turned into "follow link" before any
  mode's keys were consulted, so an agent's permission request could be
  deferred (`<Esc>`) but never answered from the menu.
  Following links with `<CR>` in help and on the dashboard is now an
  ordinary `help-mode` binding, which a popup's own `<CR>` overrides.
- **A caret no longer slides sideways when text above it is rewritten.**
  When text above the caret was rewritten without changing the number of
  lines, as a chat transcript update can do above the prompt, the caret
  moved by the length change and landed on different text. It now keeps
  its column.
- **A split keeps its caret on its text.** Editing a buffer in one split
  left the caret of another split on the same buffer at its old position,
  so it pointed at different text when you went back. The caret of a split
  you are not in now moves with edits above it, as in vim.
- **Semantic colours no longer land on the wrong characters.** A request to
  the language server made right after a keystroke reached it before the
  edit did, so the server answered for the text as it was. Semantic tokens
  were the visible case: keyword colours appeared inside comments and
  stayed. Edits now reach the server before anything asked after them,
  which also keeps hover, completion and code actions in step with what you
  typed.
- **`<C-l>` refreshes semantic colours.** `<C-l>` and `:redraw` now ask the
  language server for the visible buffers' semantic tokens again, in full.
  Before, they redrew syntax and decorations but kept the server's colours,
  so if those were wrong they stayed wrong until the next edit.

## 0.9.14 — 2026-11-06

### Added
- **`:lsp-install <Tab>` lists the servers lighthouse can install.** Plugins
  can now give an ex-command argument its completions, with the new
  `grammar.register-completion-values` call (plugin API crates 0.4.1).
- **Plugins can write to `*messages*` from background work.** The new
  `ui.notify` call (plugin API crates 0.4.1) reports an outcome when there is
  no command to echo it, such as a scan finishing. Both calls are new
  functions in the same `@0.4.0` interface, so existing plugins keep loading
  unchanged; a plugin that uses them moves its pin to `0.4.1`.
- **Diffing a conflicted file in magit opens it for resolution.** `dd` or
  `dv` on a conflicted row shows ours | working | theirs, as vim-fugitive's
  `:Gdiffsplit!` does, and `d2o`, `d3o` or `dB` in the working file takes a
  side, or both, in place of the conflict markers. A file only one side
  changed or deleted opens as a two-pane diff against the side that has it.
- **`-` from a file at a revision lists its directory at that revision.** In
  a magit file view (a file opened from a commit, a stash or the index), `-`
  opens oil on the file's directory as that revision has it, as vim-fugitive
  does. `<CR>` on a directory and `-` stay at the revision, `<CR>` on a file
  opens that file at the revision, and `<C-s>`/`<C-v>`/`<C-t>` open it in a
  split, vsplit or tab. The listing is read-only. `-` at the top of any oil
  listing now says so instead of doing nothing.
- **`:redraw` redraws the screen, as `<C-l>` does.** `:redr[aw][!]` runs the
  same redraw as the key, so the vim spelling works from the command line.

### Changed
- **magit's `cc` and `ca` in the status buffer are `C-c g c` and `C-c g a`.**
  They ran the same code under their own action names, `magit-commit` and
  `magit-commit-amend`. Those names are gone, so a binding to either now
  names `magit-global-commit` or `magit-global-amend`.
- **The built-in `:help` pages take less space in the binary.** They are now
  compressed together against one shared dictionary instead of each on its
  own, which leaves room for the docs to keep growing. `:help` opens as
  quickly as before.

### Fixed
- **The split divider keeps its own colour.** In the terminal, the divider
  between side-by-side panes picked up the dimming and syntax styling of the
  left pane's text underneath it. It now looks the same whatever that pane
  shows and whichever pane has focus.
- **`]c` and `[c` jump to hunks in the pane you are in.** In a side-by-side
  diff they always moved by the right-hand pane's line numbers, so from the
  left pane they landed on the wrong lines wherever the two sides' lengths
  differed.
- **A diff's signs and conflict keys appear as soon as it is computed.** A
  side-by-side diff could leave its gutter signs, line colours and the
  `d2o` / `d3o` conflict keys waiting for the next key press.
- **`:diffsplit`, `:diff` and magit's `dv` work on files in a git
  repository.** Each refused such a file as "already has an active diff
  session", because the file's gutter signs against HEAD held it. The diff
  you open now takes over, and the signs come back after `:diffoff`.
- **Gutter signs appear on every file you open in a repository.** A file
  opened once other buffers existed could get none.
- **`dv` in magit status works on a file's row.** It only worked inside an
  expanded diff, and on the row itself did nothing.
- **A plugin's lists and tables can go in `lattice.toml`.** Only single values
  were kept for a plugin that had not loaded yet. A list or a table, such as
  org's `[[org.capture-templates]]` or `agenda-files = ["~/a", "~/b"]`, was
  reported as "not applicable to scalar options" at startup and ignored. It is
  now kept until the plugin declares the option, and checked against what the
  plugin expects: a mismatch is reported in `*messages*` with the field that
  failed (`org.capture-templates[2].target.file: expected string`) and leaves
  the default. `init.rs` can likewise set such an option with
  `set_option_value` before the plugin loads, rather than from its
  `pre-plugin-loaded` handler.
- **magit's `dv` diffs the file against its committed version.** It set up
  the diff before opening the version it compares against, so the working
  file was diffed against whichever pane was active, usually the magit
  buffer `dv` was pressed in.

## 0.9.13 — 2026-10-29

### Fixed
- **which-key no longer leaves a strip over the command line.** Holding a
  longer prefix such as `C-c n` re-opened the hint while it was showing,
  which deleted its own buffer: the second level's hint never appeared,
  and in the GUI an empty strip stayed over the modeline and the `:` line
  until which-key next opened. The hint now refreshes to the longer prefix
  and closes when the chord resolves.
- **Tabs are named after the file they show.** A tab holding a file read
  `[scratch]` instead of the file's name; it now shows the basename, and
  `[scratch]` is left for a buffer that genuinely has no name.
- **Jumps show where they land.** `gd` (and `gD`, type definition,
  implementation) could put the cursor on the right line but off-screen
  until the next key. Every lookup — LSP jumps, picker and grep accepts,
  `:cnext` / `]q`, compile-error jumps — now centres its target like `zz`
  when it was off-screen, and leaves the view alone when it was already
  visible.
- **`<C-w>T` moves the buffer for real.** Moving a pane to a new tab could
  leave the tab showing the wrong file, without syntax highlighting, with
  the buffer's own keys dead until it was reopened — most often for
  synthetic buffers. The moved buffer is now the live one in its new tab.
- **`q` in magit returns to the file you came from.** Closing
  magit-status could land on the dashboard even when a file had been open
  just before, because the return address was remembered once and went
  stale when magit was left any way other than `q`. `q` now goes back
  along the pane's own buffer history, so it returns to the previous file
  in that pane — past any other magit views opened on top.
- **magit opens the repository you are looking at.** `C-x g` from an oil
  listing or file tree used the editor's working directory instead of the
  directory shown, and a file outside any repository silently opened the
  working directory's repository. Both now resolve from the buffer in
  front of you, and a file outside any repository says "Not a git
  repository" instead of opening an unrelated one.

## 0.9.12 — 2026-10-26

### Added
- **`gS` wraps text in a snippet.** `gS` takes a motion or text object
  like any operator — `gSiw` a word, `gSip` a paragraph, `gSS` the line,
  `gS` in Visual the selection — opens the snippet picker, and the snippet
  you pick replaces the text with the text inside it, as
  `$TM_SELECTED_TEXT`. Wrapped lines keep their indentation and nesting;
  `<Esc>` in the picker changes nothing, and `u` undoes a wrap in one step.
- **A live snippet's placeholders are highlighted**, so you can see
  where `<Tab>` goes next. The tint follows the text as you type and
  disappears when the snippet ends; themes restyle it as
  `snippet.placeholder`.
- **Snippet choices cycle.** On a `${1|one,two,three|}` choice, `<C-n>`
  and `<C-p>` swap in the next or previous option — in every copy of it —
  and keep it selected, so typing still replaces it.
- **Snippet packs load from more places, in more layouts.** Clone
  friendly-snippets into `~/.config/lattice/snippet-packs/` and its
  snippets load as they are; `:set snippet.dirs=…` adds folders of your
  own; a project's `.lattice/snippets/` applies inside that project; and
  VS Code `*.code-snippets` files work alongside `<language>.json`. Your
  own snippets override a package's, and a project's override yours.
- **`:describe-buffer` lists the buffer's completion sources** — how the
  popup opens there, each source's priority, and which are off for the
  file's language or waiting on a language server — so "why doesn't X
  complete here" has an answer.
- **Completion can open by itself as you type.** `:set
  completion.auto_trigger` opens the popup once the word before the
  cursor is `completion.min_chars` (2) characters long, or on a character
  a source declares as its trigger — `.` after an object asks your
  language server, not every word in the buffer. Off by default:
  completion still opens when you press `<C-Space>`. Markdown and plain
  text stay manual even with it on, and `[completion.per-language.<lang>]
  auto_trigger = true` turns it on for one language alone.

### Changed
- **Plugin API 0.4.0.** Wrapping text in a snippet is on the WIT surface:
  `effect` gains `expand-snippet-over` (a snippet and the range it wraps,
  what `gS` ends in), and a picker row's `expand-snippet` now carries a
  `snippet-row` — the snippet's id and, for a wrap row, the range — where
  it carried a bare string. Both change a variant's shape, so this is a new
  ABI generation: a plugin pinned to `lattice-wit = "0.3"` moves its pin to
  `"0.4"` and rebuilds, and one that builds `expand-snippet` rows wraps the
  id in a `snippet-row` with no range. Plugins without a pin rebuild on
  their own.

### Fixed
- **A commit message keeps the blank line between subject and body.**
  The commit buffer dropped every blank line, so a message with a body
  was committed as one long subject.
- **Reverting a commit shows you the message first.** `V V` / `_ V` /
  `:magit-revert` committed git's `Revert "…"` message unseen. It now
  stops before committing and opens the commit buffer on it.
- **Continuing a merge, cherry-pick, revert or rebase shows you the
  message first.** *Continue* committed git's prepared message without
  showing it. When git is about to commit, it now opens the commit
  buffer on that message; `C-c C-c` commits and carries the sequence on.
- **A diverged pull no longer fails; it stops before the merge commit and
  opens the commit buffer.** `F` / `:magit-pull` forced `--ff-only`,
  overriding your `pull.rebase` / `pull.ff`, so a pull that had to merge
  just failed. It now does what your git config says. A merge stops
  before committing and the commit buffer opens on git's message, with
  no key pressed; `C-c C-c` records the merge. `-f` in the pull menu
  restores fast-forward-only.
- **A buffer opened by background work appears without a key press.** A
  subsystem that opened a buffer when its work finished (rather than when
  you pressed a key) had the request dropped until your next keystroke.
- **Committing mid-merge starts from git's message and finishes the
  merge.** `cc` while a merge, cherry-pick, revert or conflicted rebase is
  waiting on a commit used to open an empty buffer, dropping git's message
  and its conflict list. It now starts from that message, and `C-c C-c`
  concludes the operation — two parents for a merge, the original author
  for a pick or rebase step, and the rest of a sequence carried on.
- **More snippet variables have values.** `$CLIPBOARD` holds what you
  copied in another program, not only the editor's own copies;
  `$LINE_COMMENT` and `$BLOCK_COMMENT_START`/`_END` follow the file's
  language; `$WORKSPACE_NAME`, `$WORKSPACE_FOLDER`, `$RELATIVE_FILEPATH`,
  `$CURSOR_INDEX`, `$CURRENT_SECONDS_UNIX` and `$CURRENT_TIMEZONE_OFFSET`
  work; and `$TM_FILENAME_BASE` of `.bashrc` is `.bashrc`, not empty.
- **Snippet transforms work, and malformed snippets can't hang the
  editor.** `${TM_FILENAME/(.*)\\.rs/${1:/pascalcase}/}` and
  `${1/(.*)/${1:/upcase}/}` used to leave fragments of their own syntax in
  the buffer; they now transform, a placeholder's transformed copies
  updating when you `<Tab>` past it. One malformed entry no longer drops
  every snippet in its file — the rest load and the reload says what was
  skipped. A deeply unclosed `${1:${1:…` took exponential time to read;
  accented choices (`${1|é,ü|}`) are no longer garbled; an unknown
  variable shows as a placeholder of its name; dates and times are local,
  not UTC.
- **Language servers' snippets work.** The editor never told servers it
  understands snippets, so they sent plain text: no `$1` placeholders to
  `<Tab>` through after accepting a function. It does now, and a server's
  snippet replaces the text it says to (not just the word before the
  cursor), keeps its placeholders in the right place when an import is
  added above, selects its first placeholder, and runs the server's
  follow-up command.
- **Repeated snippet placeholders update together.** In a snippet like
  `let ${1:x} = $1;` the second `x` started empty and never followed
  what you typed. Every copy now shows the placeholder's text and changes
  as you type in any of them; one undo takes back the change everywhere.
- **Multi-line snippets keep your indentation.** A snippet expanded
  inside a block put its second and later lines at column 0, and its
  indentation stayed tabs with `expandtab` on. Each line now starts at the
  line's indentation and nests with your `shiftwidth`.
- **Snippets come from your file's language.** Two languages' snippets
  with the same name — friendly-snippets has an "if" in most — could
  expand the wrong one from the completion popup. Your own snippets now
  override a built-in on the same prefix, as the docs promised. Ruby,
  Bash/Zsh, TSX and JSX files find their snippet packs (`ruby.json`,
  `shellscript.json`, `typescriptreact.json`), and `:picker snippets`
  lists the snippets for every language as well as the file's own.
  `.tsx` and `.jsx` files are now `typescriptreact` and
  `javascriptreact` throughout, so completion settings for them go under
  `[completion.per-language.typescriptreact]`, not `typescript`.
- **A snippet ends when you leave it.** Leaving Insert mode any way but
  `<Esc>`, or moving the cursor out of the snippet, left it live, and a
  later `<Tab>` jumped back into it. Expanding a snippet inside another
  replaces the outer one.
- **Moving between snippet placeholders no longer overwrites text.**
  `<Tab>` onto an empty placeholder kept the previous one selected, so the
  next key replaced everything between them; `<S-Tab>` back onto a
  one-letter placeholder did the same. A placeholder ending in an accented
  letter is now selected — and replaced — whole. A snippet without a final
  `$0` stop ends after its text, and reaching the final stop ends the
  snippet, so the next `<Tab>` types a tab instead of doing nothing.
- **`vd` deletes a selected accented character.** Visual and Select mode
  selections ending on a multi-byte character (`é`, `ü`) stopped one byte
  into it, and deleting or replacing the selection left that character
  behind.
- **`<Tab>` in a snippet goes to the next placeholder after you type in
  one.** Typing in a placeholder, or any edit while a snippet was live —
  a new line, a language server adding an import above — left the later
  placeholders where they were when the snippet expanded, so `<Tab>`
  selected the wrong text. Placeholders now move with the text, and
  overtyping one removes the placeholders nested inside it.
- **Plain-text files complete from their own sources.** `.txt` files
  were meant to complete from snippets and buffer words only, like
  Markdown, but the setting never matched them, so every source — a
  plugin's included — contributed.
- **A plugin's completion source reaches files that were already open.**
  A completion plugin (org-roam's link targets) that finished loading after
  a file was open — as files given on the command line always are — never
  offered completions in that file. Its rows are also named after the
  plugin's source in the popup's footer, instead of the word "source", and
  can no longer pile up or overwrite another source's rows.
- **Completion keeps its order and its filter.** Suggestions from
  tree-sitter and paths sank to the bottom as soon as you typed or a
  language server answered, and plugin sources (org-roam's link targets)
  always ranked last whatever priority they declared. Narrowing the popup
  to one source (`<C-b>`, `<C-o>`, …) was undone when a late answer
  arrived. The popup now ranks the same way when it opens, as you type and
  when results land, and a filter stays put.
- **Completion no longer loses a slow source's results.** A completion
  round ended at the first source to answer, so a source that answered
  empty at once — org's, in any non-org file — could close the popup before
  your language server replied, and the server's suggestions never
  appeared. Typing while a source was still answering lost its results the
  same way. The popup now waits for every source, and when all of them
  come back empty it says "no completions" instead of vanishing.
- **`]f` / `[f` in magit-status jump out of an expanded diff.** With a file's
  diff open under it (`=`), `]f` from inside the diff stepped through its
  indented lines of code one at a time instead of moving to the next entry.
  It now goes straight to the next file, stash or commit row — and `[f`
  back to the previous — wherever in the diff the cursor is.

## 0.9.11 — 2026-10-21

### Added
- **Install a plugin from its release, without building it.** `init.rs` can
  `require_release` a plugin published on GitHub — `repo`, an optional tag
  and an optional `sha256` pin — and lattice downloads the build for its own
  plugin API instead of cloning and compiling, so no Rust toolchain is
  needed. The download is checked against the release's published checksum
  (and your pin), must carry its own manifest naming the plugin, and only
  then replaces what is installed; once installed, startup makes no network
  request. Without a tag it takes the newest release built for your editor,
  and `:plugin-update <name>` (or `:plugin-update-all`) installs a newer one
  when there is one; with a tag it stays on that release until you change
  the tag. A release with no build for your editor is refused by name in `:plugins`,
  saying what it ships instead. `:plugins` shows the source as
  `release owner/name@v0.2.0`. A new function in the plugin API, so plugins
  built from source rebuild once.
- **A plugin's options can go in `lattice.toml`.** `[org]` /
  `directory = "~/notes"` used to be reported as an unknown option at
  startup and ignored: the file is read before any plugin has declared its
  options. Such a value is now held and applied when the plugin declares the
  option (and again if it reloads), and a plugin's file access sees it from
  its first load. A typo in a namespace that is already registered
  (`ui.nerd_fontz`) still warns at startup; one in a plugin's namespace is
  reported once every plugin has loaded. Where `lattice.toml` and `init.rs`
  both set an option, `init.rs` wins.
- **`init.rs` can set a plugin's options before the plugin loads.** Your
  config loads first, so a user plugin's options did not exist yet and
  `set_option` on them was rejected — they could only be set from the
  plugin's `pre-plugin-loaded` handler. Now the value is held and applied
  when the plugin declares the option, and again if it reloads, so plain
  `config::set_option("org.directory", "~/notes")` in `register_options`
  works. For an option a plugin's file access follows, that also saves a
  full reload of the plugin at every start. A name no plugin declares —
  usually a typo — is reported in `*messages*`. Only `init.rs` can do this;
  another plugin naming an option that does not exist is still refused.
  The plugin API's documentation of `set-option` changed with it, so
  plugins built from source rebuild once.
- **A plugin's file access can follow your configuration.** A plugin may
  declare `fs:write:{org.directory|~/org}` instead of a fixed path: it gets
  the directory you set in that option, or its default until you do, so no
  plugin ships with a path of its own (or its author's) baked in. The option
  must be the plugin's own. Changing the option reloads that plugin with the
  new access — setting it to the value it already has does nothing — and a
  plugin cannot change such an option itself, so it cannot widen its own
  access; only your configuration can. `:plugins` shows each grant as
  resolved, with where it came from (`fs:write ~/notes (org.directory)`, or
  `…, default`), and a write refused for falling outside it names the option
  to change.
- **A plugin can be a single `.wasm` file.** Its manifest — what
  `plugin.toml` holds — can be embedded in the component itself, as a
  `lattice-manifest` custom section; a plugin directory with the component
  alone loads. `plugin.toml` still works, and when both are present the
  embedded one is used. A manifest may also say which editor it needs
  (`min_lattice = "0.9.11"`): an older Lattice refuses it by name in
  `:plugins` — *"org needs lattice ≥ 0.9.11; this is 0.9.9"* — rather than
  failing on a field it doesn't understand.
  A plugin's source directory no longer needs a `plugin.toml` either: a
  cargo project under `~/.config/lattice/plugins/` (or your `init/`) is
  built in place and named from the manifest its component embeds.
  `--scaffold-init` and `--scaffold-plugin` now write the manifest into
  `src/lib.rs` instead of a `plugin.toml`; a config scaffolded earlier keeps
  its `plugin.toml` and keeps working.
- **Publish a plugin as a release users install without building it.**
  For plugin authors: `scripts/build-plugin.sh` builds a plugin, checks it
  carries its manifest, and packages `<id>-<version>-api<M>.<m>.wasm` with
  its `.sha256` — the API generation read from the plugin's locked
  `lattice-wit`. A plugin repository publishes on a version tag by calling
  lattice's reusable `plugin-release.yml` workflow, which checks the tag is
  the crate version and attaches both files to a GitHub release. The plugin
  authoring guide's "Publishing a release" walks through it.
- **`lattice_plugin_sdk::manifest!`** (plugin API crates 0.3.1) embeds a plugin's
  manifest in its component, so a Rust plugin needs no `plugin.toml`. It
  builds in a crate that denies unsafe code.
- **`:version`** opens a `*version*` page with what a bug report needs: the
  version, the commit it was built from (and whether the tree was modified),
  debug or release, the Rust toolchain and target, the renderer you are in,
  the plugin API generation, and where Lattice keeps its config, plugins and
  cache. `Y` copies the whole page to the clipboard as markdown.
  `lattice --version --verbose` prints the same page without starting the
  editor; plain `--version` is unchanged.
- **`<C-o>` re-reads an open `:files` list, and `:files-refresh` does it from
  anywhere.** For files created or removed while the picker is open; your
  query and the selected file stay put.

### Changed
- **`lattice --scaffold-init` writes a config that can install plugins.** Its
  world imports `plugin-manager` and it has a `register_plugins` with a
  `require_release` example commented out, so installing a plugin is
  uncommenting one block. A config scaffolded earlier needs the seam added by
  hand; `:help plugins` says how.
- **A plugin you add with `require` loads on `:reload-config`.** It used to
  be recorded and not installed until the next restart. A reload now
  installs new ones, reloads one whose build changed — or whose download
  did, as when you switch a plugin to a release or to another tag — and
  leaves the rest alone; at startup each required plugin is loaded once, by the scan of your
  plugins directory, rather than by `require` and then again by the scan.
- **The core plugins are one file each.** auto-pair, treesitter-context,
  project, comment and lighthouse carry their manifests inside their
  components; a release no longer ships a `plugin.toml` beside each.
- **Unfocused popups dim in the GUI, as they do in the terminal.** A
  `:help` or `:describe-*` popup you have not focused into is drawn dimmed,
  like any pane without focus — the GUI never dimmed popups before. Hover and
  signature-help popups are the exception in both, and stay undimmed.

### Fixed
- **A git operation pressed twice runs once.** Pushing (or fetching,
  pulling, `rebase --continue`, …) again while the first is still running
  used to start a second copy — two pushes raced, and one was rejected by
  the remote. Now the second press says *"push is already running in
  lattice"* and the first carries on. Re-running it with different flags —
  a push with `-f` after a rejection — stops the first and runs the new
  one. Operations a kill could leave half-done (pull, stash, the rebase /
  merge / cherry-pick / revert / `am` steps) are never interrupted: a
  second press is refused until they finish. To restart identical work on
  purpose, press `<C-g>`, then run it again.
- **Magit operations on one repository take turns.** Different operations
  pressed in quick succession — `s` on one hunk then the next, `s` then `u`,
  a branch created then checked out, a stash dropped then another — used to
  run at once and could fail with *"Unable to create '.git/index.lock': File
  exists"*, or land out of order. They now run one after another, in the
  order you pressed them, in the status buffer and every magit view; the
  same operation pressed again while it runs is refused, as above.
- **Magit views no longer go back to an older state.** When two refreshes
  of a view overlapped — a `gr` while the view was rebuilding after a stage,
  or two operations finishing close together — the one that started first
  could finish last and repaint what the repository looked like before the
  newer change. A view now shows only its most recent refresh, and the
  "refreshing" mark in its header stays up until the last one is done.
- **Re-running a build no longer mixes two runs.** `:compile` with a new
  command while a build was running killed only its shell: the build's
  child processes kept going, their output streamed into the new run's
  buffer, and the new run could end up reported as "terminated". The whole
  process tree is stopped now, and nothing of the old run reaches the new
  one.
- **`:recompile` while the same build is running is refused** rather than
  restarting it — *"compilation is already running — <C-g> stops it"* — so
  a stray `gr` does not throw away a long build. A different command still
  replaces the running one; `<C-g>` then `:recompile` restarts on purpose,
  and `<C-g>` alone stops a build. `:!cmd` behaves the same way.
- **`:format` never applies its edits to text that moved on.** A format
  result was applied to whichever buffer was active when it arrived — even
  if you had switched buffers or kept typing while it ran — and its edits,
  positions in the old text, landed in the wrong places. A result now
  applies only to the buffer and version it was computed for; otherwise the
  echo says it was not applied. `:format` twice on unchanged text is refused
  while the first runs, a format of changed text replaces the one in
  flight, and `<C-g>` stops a slow external formatter.
- **A plugin is built once at a time.** `:plugin-update`, `:plugin-rebuild`
  and the plugins view's `u` / `b` pressed again while that plugin is still
  building used to start a second build of it — and whichever finished
  first cleared its "building…" mark while the other was still going. A
  second press is now refused (*"`org` is already being rebuilt or
  updated"*) and the build carries on; `:plugin-update-all` and its
  siblings skip a plugin already building, and refuse to start while
  another bulk run is going.
- **The agenda and the magit project diff no longer mix two scans.** A
  project diff opened again while it was still computing could end up with
  every hunk listed twice — both scans appended into the view — and an
  agenda refreshed during a scan showed whichever scan finished last, even
  the older one. The same scan again is now refused while one runs (it keeps
  what it has walked); a different one replaces it, and the stopped scan
  adds nothing more. `<C-g>` stops a scan.
- **A search no longer stops another search, or a plugin command.**
  Starting a project search cancelled whatever search was already running —
  in another view too — and any plugin call that happened to be tied to it.
  Each search view now runs on its own: `gr` with the same query while it is
  still searching is refused (*"search: already running"*), a new query or
  a `:cd` then `gr` replaces it. `<C-g>` stops a running search, and now also
  stops whatever plugin command is running — previously only possible while
  a search was underway.
- **A live grep picker stops searching for what you typed before.** Each
  keystroke in a grep picker started a search over the whole project, and a
  newer keystroke only discarded the older search's answer — the search
  itself ran to the end. A superseded search, and a picker's first load
  once the picker is closed or replaced, is now stopped, backend process
  and all.
- **Committing, saving a note, confirming a rebase and `:magit-branch-create`
  report how they went** and refresh open magit views, like every other
  magit operation. A failure used to reach only the log, and an open status
  buffer kept showing the state from before the commit.
- **`:plugin-update` updates a plugin installed from a URL.** A `Prebuilt`
  plugin was refused with "has no buildable source" instead of being
  downloaded again; `:plugin-rebuild` still says that, since there is nothing
  to build.
- **Magit pushes a branch that has no upstream yet.** `C-c g p`, `-u`, `p`
  (and `:magit-push`) ran `git push --set-upstream` with nowhere to push, which
  git refuses for a new branch — so a branch could only be pushed the first
  time from a shell. Lattice now names the destination: the push remote git is
  configured with, or the repository's only remote; `-u` then sets the
  upstream. With several remotes and none configured it says so and points you
  at `e` (push elsewhere) rather than guessing.
- **A `Prebuilt` plugin is not downloaded again at every start.** A plugin
  `require`d from a URL was fetched on each boot even when it was already on
  disk; it is now fetched only when missing, when the URL in your config
  changed, or on update. The download also has timeouts and a size limit, so
  a server that stops answering cannot hang plugin installation.
- **The dashboard no longer shows `[+]`.** Its modeline marked it modified
  from the moment it opened — its own content counted as an edit — until
  something redrew it.
- **A plugin whose file access follows your settings no longer reloads
  forever.** With `org.directory` or `org.roam-directory` set from `init.rs`,
  org loaded, reloaded onto your directory, and reloaded again, endlessly:
  each reload dropped org's options, so the next copy started on the
  defaults and your setting moved it once more. It now reloads once and
  stays loaded.
- **A plugin is loaded once, not twice.** At startup a plugin your
  `init.rs` requires could appear twice in `:plugins` — or once beside a
  failure reading "plugin declares no loadable seam". When a setting that
  decides the plugin's file access changed while it loaded, it was reloaded,
  and the startup scan of your plugins directory could look in the moment
  between unload and load, find nothing, and load a second copy. Loads and
  reloads now take turns.
- **A plugin refused at startup shows in `:plugins`.** One that needs a newer
  Lattice, or whose manifest does not parse, was listed nowhere when it came
  from `require`; it now appears under *Failed to load* with the reason.
- **A colour name works in a style even when no palette defines it.** An org
  TODO keyword styled `fg: "magenta"` in `init.rs` showed no colour — no
  built-in palette has a `magenta` role — and logged "unknown palette key"
  on every theme rebuild. A name that isn't a palette role now falls back to
  the terminal colour of that name, or a `#rrggbb` value; palette roles still
  win, so a theme's own `green` is unchanged.
- **`*notifications*` keys work.** `<CR>` (run a notification's action), `d`
  (dismiss) and `gr` (refresh) did nothing: the actions they name were never
  registered, so they were dropped at startup with a warning in the log.
- **`<C-c>` interrupts Claude again** in a Claude Code terminal (Normal mode).
  It named a command that no longer exists under that name.
- **Semantic highlighting appears without `:e!`.** Opening a file sometimes
  asked the language server for semantic tokens and inlay hints before it had
  finished starting; the empty answer was kept, and nothing asked again until
  you edited the file or ran `:e!`. Whether you hit it depended on startup
  timing. Both are now requested again as soon as the server is ready for the
  file, and still update when it finishes indexing.
- **Hover documentation is no longer dimmed.** A hover popup (`K`, LSP hover)
  is read while the cursor stays in your file, so it never has focus — and it
  was dimmed like any unfocused pane until you focused it. `ui.dim_inactive`
  is now resolved per buffer, and hover popups turn it off, in the terminal
  and the GUI alike (see *Changed* for the other popups).
- **`:files` shows files created outside the editor the next time you open
  it.** The list is remembered for speed, and a stale one used to be corrected
  only for the open *after* next, so the first `:files` after a build or a
  `git checkout` still missed the new files. It now opens on the remembered
  list at once and replaces the rows a moment later, when the re-read lands.
- **Visual-block `c` changes every row.** After `<C-v>` and `c`, the text you
  typed replaced the block on the top row only; the rows below were left with
  the block deleted and nothing in its place. It now lands on every row the
  block covers, as `I` already did, and one `u` takes it back off all of them.
  Rows too short to reach the block are left alone, as in Vim.
- **Visual-block `I` skips rows that end where the block starts.** A row
  exactly as long as the block's left column got the inserted text added to
  its end; Vim leaves it alone, and now so does Lattice.
- **`cc` in magit-status commits in the status buffer's repository.** The
  commit buffer it opened showed nothing staged and `C-c C-c` committed
  nothing, unless the editor had been started in that same repository.
  `cc` and `ca` now open the same commit buffer as `C-c g c` / `C-c g a`.
- **An image opened directly fits the window.** `:e photo.png` in the GUI
  scaled a large picture to the pane's width only, so a tall screenshot or
  portrait photo ran off the bottom of the window. It is now scaled down to
  fit both the width and the height, and re-fitted when the pane is resized.
  Small images still show at their own size.
- **The cursor ignored hidden link markup in the terminal.** With markdown
  links shown as their text, `$` on a line ending in a link put the terminal
  cursor where the hidden URL would have been, and on a line with wrapping
  off it could scroll the view sideways past the text. The cursor now lands
  just past the link's text, in the terminal and the GUI alike, and the GUI's
  block cursor no longer shows the hidden `)` under it.

### Documentation
- **The org plugin installs by release.** `org.md` leads with
  `require_release`, which installs a published org without a Rust
  toolchain; building it yourself now checks out a release tag (the README
  names the current one) and copies one `.wasm` — no `plugin.toml`. A new
  section says where org may write (`org.directory`, `org.roam-directory`)
  and that setting those options is the permission.
- **Installing plugins from `init.rs`** is documented in `:help plugins` —
  a released build with `require_release`, or building from source with
  `require` — which lattice's own docs had never shown.
- **Plugin options in `lattice.toml`** — `options.md` documents setting a
  plugin's options there, when it is held until the plugin loads, how typos
  are reported, and that `init.rs` wins over it.
- **`:help plugins` explains grants that follow your configuration**
  ("Capabilities and your configuration"): that setting an option like
  `org.directory` is also what decides where the plugin may write, how to
  see the resolved paths in `:plugins`, and why a plugin cannot change them
  itself. The plugin authoring guide documents `manifest!`, option-bound
  grants, `min_lattice`, and the `lattice-manifest` section format for
  toolchains other than Rust.

## 0.9.9 — 2026-10-15

### Added
- **Markdown links render as their text.** Outside Insert mode,
  `[the guide](guide.md)` shows as `the guide` and `<https://…>` as the bare
  URL; Insert mode shows the markup again. Display only, so the file is
  unchanged.
- **`<CR>` follows markdown links.** In a markdown file, `<CR>` on
  `[text](#heading)` jumps to that heading, on `[text](other.md)` or
  `[text](other.md#heading)` opens the file (relative to the current file),
  and on `[text](https://…)` or `<https://…>` opens your browser. `<C-o>`
  returns to the link. `:help markdown-mode` has the details.
- **Language servers for HTML, CSS, JSON, YAML, TOML, Bash, Markdown and
  Ruby.** Opening one of these files now starts its standard server when
  it is on your `PATH`: the VS Code HTML / CSS / JSON servers,
  `yaml-language-server`, `taplo`, `bash-language-server`, `marksman` and
  `ruby-lsp`. `:help lsp` lists the binaries and how to install them.
- **`:lsp-install` for Lua, TOML and Markdown.** `lua-language-server`,
  `taplo` and `marksman` join `rust-analyzer`: downloaded, checked against a
  pinned SHA-256 and used in place of any copy on your `PATH`, on Linux and
  macOS.
- **`:lsp-install typescript-language-server`.** Servers with no download
  can now be installed by their package manager: lighthouse runs `npm` with
  an exact version pin into its own directory, shows npm's output in the
  install buffer, and uses the result like any other install. TypeScript,
  JavaScript, TSX and JSX files then get the managed server. Needs `npm` and
  Node 20 or later.
- **`:lsp-install` for Python, Go, Bash, YAML, HTML, CSS and JSON.**
  `pyright`, `bash-language-server`, `yaml-language-server` and the VS Code
  HTML / CSS / JSON servers install with `npm`; `gopls` with `go install`.
  Every language lattice has a server for can now get one from
  `:lsp-servers`, except C / C++ (clangd) and Ruby (`gem install ruby-lsp`).

### Fixed
- **`$` in a popup scrolls it sideways.** Help pages don't wrap (so tables
  keep their columns), but moving to the end of a line wider than the popup
  left the cursor past the popup's right edge instead of scrolling the
  content. The popup now scrolls horizontally to keep the cursor in view, in
  the terminal and the window.
- **GUI: horizontal scroll moves the text, not just the cursor.** With
  ligatures on (the default), scrolling sideways (`zl`, `zh`, or a cursor
  past the edge with `nowrap`) moved the cursor and highlights while the
  text stayed put, so the cursor landed in the wrong place on the line.
- **TypeScript and C++ syntax highlighting is complete.** In `.ts`, `.tsx`,
  `.cpp` and `.hpp` files, strings, comments, numbers, function names and
  most keywords rendered as plain text; only the type annotations (and C++'s
  own additions) were coloured. They now highlight like JavaScript and C.
- **JSX is highlighted, and `.jsx` files are recognised.** HTML tags and
  attributes inside JSX are coloured in `.js`, `.jsx` and `.tsx` files, and
  `.jsx` files open as JavaScript instead of plain text.
- **The TypeScript server understands `.tsx`, `.js` and `.jsx` files.**
  Every file it handled was announced as TypeScript, so JSX in `.tsx`
  files was reported as errors and plain JavaScript was type-checked as
  TypeScript. Each file is now sent as what it is (`typescriptreact`,
  `javascript`, `javascriptreact`), and `clangd` hears `c` for a `.c`
  file instead of `cpp`.

## 0.9.8 — 2026-10-14

### Added
- **GUI on macOS: accented characters, emoji and input methods.** In the
  window, dead keys now compose (`Option-e` then `e` types `é`), holding a letter
  opens the macOS accent picker, the emoji panel inserts, and an input
  method's in-progress text is shown underlined at the cursor. This applies
  wherever you type text: Insert, Replace, the `:` line, search and picker
  queries. Normal and Visual mode still take keys as pressed, so an active
  input method never intercepts a command.
- **GUI on macOS: `Option` types its character unless a binding claims it.**
  `Option-3` types `£` where it used to type `3`. A chord a mode binds, such
  as org's `<M-CR>`, still runs the binding, and a terminal pane still gets
  `Option` as Meta.
- **GUI: open files from the operating system.** Drop a file on the window,
  or open one with Lattice from Finder or `open -a`, and it opens as `:e`
  would. The window title shows the active file's name, and macOS has a
  Lattice menu with Quit.
- **GUI: an Edit menu on macOS.** Undo, Redo, Cut, Copy and Paste, with the
  usual Cmd shortcuts. Each is the vim command it names on the system
  clipboard register: Copy and Cut act on the Visual selection (`"+y`,
  `"+d`), and Paste is `"+p` (over the selection in Visual) and `<C-r>+`
  while typing.
- **The rest of vim's put commands.** Only `p` and `P` in Normal mode
  existed. Now, in the terminal and the window alike:
  - `3p` puts the text three times.
  - `gp` / `gP` put and leave the cursor just after the new text.
  - `]p` / `[p` put linewise text re-indented to the current line.
  - `p` over a Visual selection replaces it, and the replaced text becomes
    the unnamed register; `P` replaces it and leaves the registers alone.
  - `:put`, `:put!`, `:5put a` put a register as a whole line below or
    above a line.

### Changed
- **Plugin API 0.3.0.** `app-effect` gains the put family: `put` (with a
  `put-spec` for `gp` / `]p` and friends), `put-over-selection` and
  `put-line`. Adding cases to a variant changes its shape, so this is a new
  ABI generation: a plugin pinned to `lattice-wit = "0.2"` must move its pin
  to `"0.3"` and rebuild, and one that matches on `app-effect` exhaustively
  needs arms for the new cases. Plugins without a pin rebuild on their own.
- **`lattice` opens a window.** The GPU renderer is the default; `lattice
  --tui` opens the terminal renderer, which stays first-class. With no
  display reachable (an SSH session, a server, a Linux console) a bare
  `lattice` opens in the terminal on its own. `lattice --gui` insists on a
  window and reports an error if it cannot have one. The terminal-only
  build is unchanged: it has no window, so it opens the terminal.
- **Motions and operators are one round-trip to the editor core**, in both
  the terminal and the window. Only typed characters took the fast path
  before; `j`, `w`, `x`, `dd` and the rest each made several round-trips,
  which is most noticeable with a key held down.

### Fixed
- **Backspace, `~` and Replace mode on accented letters and emoji.** These
  acted on one byte of the character instead of the whole character.
  Backspacing the last `é` on a line removed the line and left the cursor
  on a row that no longer existed; `~` and `R` corrupted the character.
  All three now work on whole characters, in the terminal and the window.
- **GUI: the cursor no longer slips under the bottom edge below large
  headings.** A markdown or org heading is drawn taller than a normal row,
  and scrolling counted it as one row, so with headings on screen the last
  line or two could be clipped. Scrolling, paging, `zb` and `H`/`M`/`L` now
  count a heading at the height it is drawn.
- **Putting a line below the last line no longer leaves a blank line at the
  end of the file.** `yyGp` in a file ending with a newline added one.
- **`p` after a multi-byte character puts after the whole character.** It
  stepped one byte, which is not a place text can go.
- **GUI: LSP semantic highlighting works.** The window showed only
  tree-sitter colours; a language server's semantic tokens were painted in
  the terminal alone. Both now show them, and in the theme's colours rather
  than fixed terminal ones. Deprecated symbols are struck through, and
  `static` / read-only ones italic, in both.
- **Terminal: a code block or cursor line holding non-ASCII text is tinted
  to the pane's edge.** The fill was measured in bytes, so a row of
  box-drawing characters (a diagram in a fenced block) left a ragged strip
  of the terminal's own background down the right-hand side.
- **GUI: the command line shows a caret.** The `:` line, the search line
  and prompts drew the text you typed and nothing to say where you were in
  it. They now draw a caret at the cursor, and the `:` line shows the same
  trailing hints as the terminal: `press a chord`, the completion count, a
  live error, the command's parameter hint.
- **Terminal: the `:` line's caret is in the right column after a
  multi-byte character.** It was placed by byte count.
- **GUI: file-tree, oil and help panes are labelled in the modeline**
  (`[tree] <root>`, `[oil] <dir>`, `[help] <title>`), as they are in the
  terminal, and an oil listing with unapplied edits is marked `[+]` in both.
- **GUI: the completion popup opens at the text you are completing**
  instead of in the window's top-right corner, with its documentation panel
  beside it.
- **GUI: `<Esc>` inside a focused popup cancels a search there first**
  instead of closing the popup with the search half-typed. Moving between
  splits with `<C-w>` also uses the window's real width now.
- **GUI: terminal panes show bold, italic, dim and strikethrough text**, and
  search hits are underlined instead of looking like the current match.
- **GUI: completion ghost text.** With `completion.ghost_text` on, the rest
  of the top candidate is shown dimmed after the cursor, as in the terminal.
- **GUI: completion and hover popups line up with the text in a split or
  beside a gutter.** They were placed as if the pane started at the window's
  left edge with no line numbers.
- **GUI: the expanded command line (`<C-x><C-e>`) is syntax-coloured** on its
  first line, as the one-row `:` line is.
- **GUI: symbol highlights distinguish reads from writes.** With a language
  server attached, the other occurrences of the symbol under the cursor were
  all tinted as reads. Writes and plain textual occurrences now get their own
  theme colours, as in the terminal.
- **GUI: a `:s` preview strikes through the text it will replace**, as the
  terminal does.
- **GUI: the modeline's hover tooltip follows the theme.** It was a fixed
  dark box, on light themes too.
- **GUI: `:set relativenumber` works.** The window's gutter always showed
  absolute line numbers.
- **GUI: closing the window no longer discards unsaved work.** The close
  button and Cmd+Q closed the window without asking the editor. They now
  behave like `:qa`: with an unsaved buffer the window stays open and the
  message line says which buffer.
- **GUI: `lattice --gui --tutor` opens the tutor.** The flag was ignored in
  the window.
- **GUI: the completion popup's keys work, and so do snippet tabstops.** In
  the window (`--gui`) the insert-completion popup opened and `<C-n>`, `<C-p>`
  and `<C-y>` went to the buffer underneath; `<Tab>` did not move between a
  snippet's placeholders. The terminal was unaffected.
- **GUI: a macro that opens a file and then edits it replays in order.** It
  replayed as "edit, then open", so the text landed in the buffer the macro
  was started from.
- **GUI: typing is one round-trip to the editor core per character**, down
  from four, and the window no longer does editor work while painting a frame.
- **GUI: results that arrive on their own no longer wait for a keypress.** A
  file opened by a picker whose accept finished in the background appeared
  only when you next pressed a key, and so did a quit raised by a mouse
  click.
- **GUI: toggling `ui.nerd_fonts` redraws the file tree's icons** instead of
  leaving the old glyphs in place.
- **The keys in `:plugins` work on a plugin that failed.** `b`, `r`, `u` and
  `<CR>` did nothing on an entry under *Failed to load* or *Build failed* —
  the plugins you most want to rebuild were the ones no key reached, and
  getting one back took `:plugin-load <path>` or a restart. The cursor on a
  plugin's name there, or anywhere in the error under it, is now that plugin:
  `b` rebuilds and loads it, `r` tries the load again, `u` fetches first. A
  plugin `init.rs` requires that has never built can be rebuilt this way too.

## 0.9.7 — 2026-10-11

### Added
- **Lattice can install language servers.** `:lsp-install rust-analyzer`
  downloads the server, checks it against a pinned SHA-256, unpacks it into
  a directory lattice manages, and uses it from then on — no `PATH` entry
  and no toolchain. It runs in the background and reports each step live in
  `*lsp-install:<server>*`; a download that fails its check installs nothing
  and leaves nothing behind. `:lsp-servers` lists the servers with their
  state and has keys on each row (`i` install, `u` update, `x` uninstall,
  `<CR>` its log). `:lsp-update` and `:lsp-update-all` move to a newer
  pinned version without a moment with no server, and `:lsp-uninstall`
  removes one. Installed servers are used for files opened afterwards and
  survive restarts. rust-analyzer ships in the list, for Linux and macOS on
  x86_64 and aarch64; add your own, or pin a different version, with a
  `registry.toml` in the plugin's data directory. This is a new bundled
  plugin, `lighthouse` — `:help lighthouse`.
- **Plugins can download, unpack and run things, and show their progress.**
  Plugin API 0.2.0 adds `http-download` (to hosts the manifest names, with a
  mandatory SHA-256), `extract-archive`, `set-executable`, `spawn-process`
  (bundled plugins only) and `register-server`, all of which return at once
  and report through events; `output-append` / `output-status` /
  `output-reset`, for a read-only buffer a plugin fills while it works; and
  `host-platform` and `data-dir`. A plugin's own data directory no longer
  needs an `fs:` capability to be used by these calls. Existing plugins need
  rebuilding against 0.2.0.

## 0.9.6 — 2026-10-10

### Added
- **Ex ranges.** A `:` line takes vim's addresses: line numbers, `.`, `$`,
  `%`, marks (`'a`, `'<`, `'>`), `/pattern/` and `?pattern?`, and `+n` / `-n`
  offsets, alone or as a `from,to` pair. `:d`, `:y`, `:>`, `:<`, `:s`, `:g`
  and `:narrow` act on the range (`:2,5d`, `:.,$s/a/b/`, `:'a,/end/>`), and a
  range with no command jumps to its last line (`:$`, `:/TODO/`). Before,
  only `:42`, `%s` and the `:'<,'>` prefix were understood.
- **`:!` runs shell commands.** With a range it filters: `:%!sort`,
  `:.!date`, `:'<,'>!jq .` pipe those lines through the command and replace
  them with its output, as one undo step. It runs in the background, so a
  slow command does not freeze the editor; if the buffer changes before it
  finishes, the output is discarded rather than written over your edit.
  With no range, `:!cmd` runs the command and streams its output into its
  own `*shell-command*` buffer (`<C-c>` stops it, `gr` runs it again). It
  is separate from `:compile`: the output is not parsed for errors, and a
  one-off command never replaces a build's output, its error list or the
  command `:recompile` re-runs. The buffer is highlighted as shell.
- **`'<` and `'>` are motions.** They jump to the start and end of the last
  Visual selection (`` `< `` and `` `> `` to the exact column), and they
  compose with operators, so `d'>` and `y'<` work. Before, they were
  understood only in the `:'<,'>` prefix.

### Fixed
- **Highlighting waited for a keypress after a background change.** When
  a buffer's text changed on its own (a filter's result, a formatter, a
  server's edit, streamed output), its syntax colours were not refreshed
  until the next key. They now catch up as the change lands.
- **A buffer with no file could not take a built-in language from its
  mode.** A mode, including a plugin's, that names a built-in language such
  as `bash` now has its file-less buffers highlighted with it. Before, only
  plugin-provided languages worked this way.
- **`:describe-key` could not take a mode prefix.** Typing `i_` and then
  a chord described `i` as soon as it was pressed. The prompt now waits
  after a mode letter, so `i_<C-n>`, `n_j` and the rest work again; press
  `<CR>` to describe the letter on its own.
- **`:format` timed out on large files.** An external formatter whose
  output ran past 64 KiB was reported as timed out when it was only waiting
  to be read.
- **`:'<,'>s/…/…/` substituted on the cursor line only.** It now covers the
  selected lines, as the prefix says.
- **A table with links in it did not line up.** table-mode measured a
  `[label](url)` cell as the width of its label, which is how a help page
  shows it and not how a buffer does, so every other row was padded short
  by the length of the URL and the pipes drifted apart. Cells are now
  measured as written.
- **A proper markdown table lost its highlighting.** With a header and a
  `|---|---|` row, bold, code spans and links inside the cells were shown as
  plain text; the same rows without the rule were coloured. Cells are now
  highlighted either way.

## 0.9.5 — 2026-10-09

A reading release. Build output and diffs that had been arriving as plain
text are coloured: `*compilation*` now reads a compiler error the way
`:plugins` does, for rustc and for tools that report on one line, and the
project diff shows what was added. Two of these were not missing features
but colour that was computed and then never reached the screen.

### Fixed
- **`*compilation*` showed a compiler error as plain text.** A build's
  output is captured through a pipe, which makes cargo and rustc drop
  their colours, so an error looked like the lines around it. The buffer
  now reads a diagnostic the way `:plugins` does: severity-coloured
  labels, a dimmed gutter, carets in their diagnostic's colour, the
  `-->` location as a link, styled backtraces.
  One-line diagnostics from other tools (`main.c:10:5: error: …` from
  gcc, clang, eslint; a Rust panic; any `file:line`) are styled as well,
  from the same match that makes them jumpable.
- **Colour a tool forced on never reached `*compilation*`.** Output from
  `cargo build --color=always` had its escape codes stripped, as
  documented, but was then shown uncoloured. It is painted now.
- **The project diff was never coloured.** `:magit-project-diff` drew
  its deleted lines but left added and changed lines in plain syntax
  colours, with no green and no row tint. They are styled now.
- **Indent guides ran through a build log.** They drew a bar beside
  rustc's own gutter; `*compilation*` no longer shows them.
- **A secondary `--` beside a primary `^^^` coloured the whole line
  blue**, in `:plugins` as well. Each underline now takes its own colour
  and the message follows the primary one.

### Changed
- **A jumpable line in `*compilation*` looks the same in the terminal and
  the GPU window.** The row keeps its background tint; the location on it
  is now a link in both, where before only the terminal coloured the path
  and did so with a colour no theme could change.
- A search match or a selection on a jumpable line is no longer painted
  over by the row tint.

### Project
- The repository has a Sponsor button, and the README, site and issue
  chooser link the Discord server.

## 0.9.4 — 2026-10-09

A first-config release. `lattice --scaffold-init` produced a config that
did not compile in 0.9.2 and 0.9.3; that is fixed, the scaffolds now check
for the Rust toolchain they need, the editor builds a plugin you are
writing the way it builds your config, and a build that fails — any
plugin's — is shown in `:plugins` in full instead of being left in
`:messages`.

### Fixed
- **`--scaffold-init` and `--scaffold-plugin` wrote code that did not
  build.** The starter `src/lib.rs` had fallen behind the plugin API, so a
  fresh config failed to compile and never loaded. Both are fixed, and CI
  now builds what each scaffold writes.
- **A build that failed was invisible.** An `init.rs` that had never built
  did not appear in `:plugins` at all, and one running its previous build
  read `cached`; the reason was only in `:messages`. `:plugins` now lists it
  under *Failed to load* or *Build failed* with the whole compiler report.
  This holds for every plugin the editor builds: your config, a failed
  `:reload-config`, the plugins your config `require`s, and plugin projects
  in your plugins directory. A plugin directory with a manifest and nothing
  loadable in it is reported too, instead of skipped with a log line.
- **Your config rebuilt on every start.** A config built in its own
  directory counted the build's output — the component, `Cargo.lock`, the
  plugin's saved state — as a source change, so cargo ran at every start
  even when nothing had changed. An unchanged config is now a plain load.
- **A scaffolded plugin could not be built by the editor.** Its world was
  written to `wit/plugin.wit`, a file the editor rewrites before each
  build. New scaffolds use `wit/user-plugin.wit`; an existing one is moved
  there automatically.
- **`-` in a file buffer opens oil at that file's directory again.** It
  had stopped doing anything outside a listing.
- **The `.deb` is named `lattice-gui` inside as well as out.** The package
  was published as `lattice-gui-<ver>-<arch>.deb` but declared itself
  `lattice-cli`, with a placeholder description. It now provides, conflicts
  with and replaces `lattice-cli`, so an existing install upgrades in
  place. ([#6](https://github.com/dhruvasagar/lattice/issues/6))
- **The site's version badge follows the release.** It stayed on the
  previous version after 0.9.3 shipped.

### Added
- **The editor builds the plugin you are writing.** A plugin project in
  `~/.config/lattice/plugins/` — a manifest beside a `Cargo.toml`, which is
  what `--scaffold-plugin` writes — is compiled at start when its source
  has changed, like `init.rs`. `b` on its row in `:plugins` rebuilds and
  reloads it, and `:plugin-load <dir>` builds one that is not loaded yet.
  No more `cargo build` and copying the component by hand.
- **The scaffolds check the toolchain.** A release archive needs no Rust,
  but `init.rs` is compiled on your machine. `--scaffold-init` and
  `--scaffold-plugin` now say whether `cargo` and the `wasm32-wasip2`
  target are present, run `rustup target add wasm32-wasip2` for you when
  rustup is installed, and otherwise print the commands. `install.sh`
  mentions it when `cargo` is not on your `PATH`.
- **Highlighted error reports in `:plugins`.** Compiler output and trap
  backtraces are shown the way a terminal would show them: the `error[…]`
  label in the error colour, `-->` locations as links, the gutter dimmed,
  carets in the colour of their diagnostic. The header counts build
  failures.
- **`:plugins` updates itself.** The view re-renders when a plugin loads or
  unloads and when a build starts, fails or finishes, so a failing
  `:reload-config` puts its error on screen without a keypress.
- **Opening oil with no directory lands on the file you came from**,
  including a bare `:Oil`.

### Changed
- **A long build log keeps its first eighty lines, not its last twenty**,
  and drops cargo's `Compiling …` progress. The first error is usually the
  cause; the tail was the summary.
- **A build failure names the toolchain only when the toolchain is at
  fault.** "Is the target installed?" used to follow every compile error;
  a missing `cargo` now says "Rust is not installed" with the commands to
  fix it.
- **`-` is bound once, by `oil-global-mode`**, in every buffer rather than
  separately in each listing mode. Behaviour is unchanged.

### Documentation
- `init.md` opens with what a programmable config needs (Rust, the
  `wasm32-wasip2` target, network for the first build) and no longer tells
  you to run `cargo build` and copy `init.wasm` by hand — the editor builds
  it on first start and on `:reload-config`.
- New troubleshooting entry for a config that does not load;
  `plugins-mode.md` documents the failure sections and live refresh.

## 0.9.3 — 2026-10-07

A fixes release: Windows paths work end to end, a plugin write grant can
no longer be escaped, `:files` opens instantly, and the plugin API and
Rust API now have generated reference documentation.

### Added
- **Generated API documentation.** The plugin API reference is now built
  from the WIT itself: one page per seam with full signatures and types,
  an index, a JSON export, and examples extracted from guests that CI
  compiles. The Rust API is published as rustdoc at `/api/`, with a
  generated crate map. For agents there is `llms.txt`, `llms-full.txt`
  and a Markdown mirror of the site.
- **`<Esc>` closes help everywhere.** In a help or describe buffer `<Esc>`
  now closes it in every display mode, including a split, where it used
  to do nothing.

### Changed
- **`install.sh` installs the GUI build by default.** That binary is a
  superset: it runs the terminal UI unless started with `--gui`. Where a
  release has no GUI build for the platform the script falls back to the
  terminal build. `--cli` pins the terminal build, `--gui` now requires
  the GUI one, and `LATTICE_MODE` sets either from the environment.
- **`:files` opens instantly.** The walk is parallel and honours
  `.gitignore` / `.ignore` properly instead of a hardcoded skip list, and
  the project's file list is warmed in the background at startup, so the
  first open no longer waits on a cold filesystem.

### Fixed
- **A plugin could write outside its write grant.** A path that did not
  exist yet and contained `..` (`<grant>/new/../../elsewhere`) was
  compared without being normalised, so the write was permitted outside
  the granted directory. It is now resolved before the comparison.
- **Windows paths.** A sweep across the editor:
  - LSP locations open: a `file:///C:/…` URI converts back to a path
    Windows can open, so go-to-definition, references and `*problems*`
    land on the file.
  - The grep picker opens (`rg.exe` / `ag.exe` / `grep.exe` are found on
    `PATH`), and the directory picker lists a canonical `\\?\C:\…` root
    and walks up from `~`.
  - Paths under home display as `~\…`, and `:cd` / completion list a
    directory named by a canonical path.
  - Magit's interactive rebase (drop, edit, reword) works: the editor
    path git is handed is quoted.
  - The project plugin names projects by their folder, inline media
    accepts a rooted path without a drive, and source links in help keep
    their separators.
- **Bundled plugins load when `lattice` is a symlink.** With
  `~/.local/bin/lattice` linked to a binary elsewhere, the plugins in
  `~/.local/share/lattice/plugins` were never found, silently. The lookup
  now tries beside the path you ran, then beside the file it points to.
- **A far-away edit in a large file could abort the editor.** An edit
  below the rendered window of a large file (`:2500d` from the top of a
  5000-line file, or an LSP edit far from the viewport) attempted a
  multi-hundred-gigabyte allocation.
- **Help in a split shows the help.** With `help.describe-display` set to
  a split or in-pane mode, the pane painted the buffer underneath; and in
  the GUI an empty floating popup was drawn beside it.
- **`<C-g>` cancels a stuck `:` line, search or prompt again.**
- **`*problems*` and the references view are syntax-highlighted**,
  including for languages a plugin provides.
- **Inline code is legible on the cursor line** in markdown and org, in
  every theme.
- **Inline images stay current.** When an edit or resize overtook a slow
  image refresh, the older result could land last and leave the images
  stale until the next edit.
- **A finished `git bisect` is recognised** on a git that quotes the term
  (`is the first 'bad' commit`).
- **Agenda and other scanned views are deterministic.** A root is walked
  in file-name order, so the same directory gives the same view on every
  machine.

## 0.9.2 — 2026-09-28

Inline images and SVG, any picker's results into the error list, and a
wide sweep of path-handling and GPUI-parity fixes.

### Added
- **Send any picker's results to the error list.** `<C-q>` in any picker
  sends the rows that survived your query to the error list — telescope's
  `send_to_qflist` — and opens the `*problems*` view over them. Narrow a
  grep or references list, `<C-q>`, then walk it with `:cnext` / `]q`. The
  row text you saw becomes each entry's line. Turn the auto-open off with
  `picker.send-opens-problems=false` to populate the list silently.
- **Inline images and SVG.** `:e diagram.png` opens a picture, and images
  and SVG render inline in a document, sized to their block.
- **Open a listing entry into a split or tab.** In oil and the file tree,
  `<C-s>` / `<C-v>` / `<C-t>` open the entry under the cursor in a
  horizontal split, a vertical split, or a new tab — the chords the picker
  already uses.
- **Every picker has a help page.** `<C-h>` inside a picker opens that
  picker's own page, and each built-in source — files, grep, jumps,
  history, marks, LSP, magit — now has one.
- **Full-width code-block background in markdown**, in both renderers,
  driven by a `@codeblock` capture; and a distinct colour for INFO lines
  in `*messages*`.
- **Taller help popups** — the 40-row cap on centered help popups is gone.

### Changed
- **The plugin ABI is versioned on its own.** `lattice-wit` and the plugin
  SDK crates now carry their own versions, independent of the editor's,
  and the `wit/` package moved into the crate that publishes it — so an
  editor patch release no longer churns a new version at every plugin
  author. The ABI contract a plugin author signs is now documented.

### Fixed
- **Path handling honours what you typed.** `~` expands in the rooted file
  pickers, `:w <path>`, `:Tree <root>`, `:plugin-load` and inline media
  paths; a bare `:cd` finds `HOME` on Windows; caches moved under the
  config home.
- **GPUI parity.** Syntax now reparses on every keystroke (it was lost on
  the first edit and never returned); a declined chord falls through, so a
  plugin's keys (auto-pair) are no longer dead; the transient `<CR>` fires
  the `<C-n>` / `<C-p>`-selected row; the gutter stays parallel to content
  across image rows; and a picker accept's follow-up effects (the
  branch-delete confirm) run.
- **Oil / file-tree focus.** The active pane follows its buffer, and a file
  keeps its syntax highlighting when focus moves to a non-Document pane.
- **Unreachable commands.** `:oil`, `:format` and `:reload-snippets` are
  reachable again, and `<CR>` in `:history pane-buffers` now walks.
- **`:reload-config` recompiles `init.rs`**, so a config change takes
  effect on reload.
- **Read-only buffers** gate on the buffer's read-only property, not its
  kind, and folding no longer counts as a mutation the gate rejects.
- **A minibuffer resolves keys in its own context**, not Insert's.
- **Git.** Reads no longer take the index lock out from under writes, and
  finishing a magit commit starts the next one clean.
- **A plugin grammar registered after its major mode re-attaches**, so its
  syntax highlighting appears instead of staying plain.

## 0.9.1 — 2026-09-23

A fourth bundled plugin, one data-loss fix, and an honesty pass over the
docs the first 0.9 users read.

### Fixed
- **Plugin data survives an upgrade (Linux).** A plugin's private store
  lived in `~/.local/share/lattice/plugins/`, which is also where
  `install.sh --prefix ~/.local` puts the bundled plugins — and the
  installer replaces that directory. Every reinstall deleted every
  plugin's saved state. Data now lives beside the plugin, under
  `~/.config/lattice/plugins/<name>/data/`, and existing directories are
  carried over on first start. **If you reinstalled 0.9.0 on Linux, that
  state is already gone and cannot be recovered.** macOS was unaffected.
- **The docs named config files that do not exist.** `options.md` told you
  to write `~/.config/lattice/init.toml`; the file lattice reads is
  `~/.config/lattice/lattice.toml` (a project's is
  `.lattice/config.toml`). Thanks to the reporter of issue #3.
- **`lsp.md` documented an `lsp.toml` that nothing loads.** The page now
  says what is true: which servers are built in and what each needs on
  your `PATH`, that the list is not configurable yet, that server settings
  come from `[lsp.<section>]` in `lattice.toml`, and the `lsp-*` command
  names that are actually registered.
- **SQL comments.** The comment text objects looked for `//` in `.sql`
  files, where a line comment is `--`.
- **`:describe-key`** reports a composed chord as its operator, keeps the
  layer and source of every row, and no longer mangles bracket chords.
- **Plugin provenance.** A plugin's chords, seams and describe-views name
  the plugin that contributed them, and every chord an operator composes
  (`gcap`, `gcF{c}`) stays in its plugin's mode layer rather than leaking
  into the universal one.

### Added
- **`comment`, the fourth bundled plugin.** `gc` toggles line comments as a
  real operator, so it composes with any motion or text object — `gcc`,
  `gcap`, `gci{`, `3gcc`, and `gc` over a Visual selection. It is
  contributed from WASM: the first operator to cross the plugin boundary.
- **The plugin API grew what that needed:** an operator receives the
  document it operates on, and a plugin can declare its own chord, bound
  in its own mode's layer so `:set comment.enabled=false` takes the keys
  with it.
- **A `/plugins/` section on the site**, with each plugin's page built from
  the manual the plugin itself ships.
- **Command-line completion for command arguments.**

## 0.9.0 — 2026-09-20

The first installable release. Alpha: the editor is usable; the
distribution is new.

### Editing
- Vim modal grammar: operators, motions, text objects, registers, counts,
  macros recorded as command invocations, folds, marks, a unified position
  history (jump list + mark ring), surround, narrowing, soft wrap.
- Unified command dispatch — the `:` line, the palette, plugin
  contributions and the grammar all flow through one registry.

### Code intelligence
- LSP: completion, diagnostics, hover, rename, references, inlay hints,
  document symbols, code actions, signature help, semantic tokens,
  selection ranges, folding ranges.
- Tree-sitter highlighting for 20 languages, incremental and O(viewport).

### Git
- A magit port: status, hunk-level staging, commit, amend, rebase, blame,
  log, branches, stashes, submodules, notes, cherry-pick, with transients.
- A diff and merge subsystem — inline, side-by-side, three-way, `]c` / `[c`,
  `do` / `dp`.

### Extensibility
- A WebAssembly Component Model plugin host: capability-gated, fuel-limited,
  crash-isolated, one store per plugin instance.
- Configuration is Rust compiled to WASM (`lattice --scaffold-init`), with
  TOML for static option overrides.
- Three bundled plugins ship with every build: auto-pair,
  treesitter-context, project.

### Interface
- Two renderers: a first-class terminal peer and a GPU-rendered window
  (`--gui`, opt-in at 0.9).
- Everything is a buffer — file tree, diagnostics, search results, terminal,
  git views, help.
- Pickers, which-key, a dashboard, notifications, themes, a tutor
  (`:tutor`), and self-documenting help for every command, option, mode and
  key.
- Coding-agent integrations: Claude Code attaches over MCP, and `:opencode`
  runs opencode's own TUI in a terminal buffer. An ACP-buffer alternative
  gives opencode a lattice-owned conversation buffer with interactive diff
  review; it is not the default path at 0.9.

### Distribution
- Release archives for macOS, Linux and Windows on x86_64 and aarch64, plus
  Linux `.AppImage` and `.deb`, checksums and build provenance.
- `install.sh` for macOS and Linux.

### Known limitations
See [known limitations](https://dhruvasagar.github.io/lattice/docs/start/known-limitations/). The short version:
binaries are unsigned, LSP servers must be installed by hand, syntax colours
are not fully themeable, and the GPU renderer is not yet at parity with the
terminal one.
