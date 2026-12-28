---
summary: "loading-mode: on a buffer whose file is still being read, or could not be read; it keeps the buffer read-only until the text is there."
related: [buffers, read-only-mode]
---

# loading-mode

The minor mode on a buffer whose **file has not been read yet**, or
**could not be read**.

You don't turn it on. Opening a file reads it away from the editor's
own thread, so a slow disk, a network mount or a large file cannot stop
you typing elsewhere. Most files arrive at once and the buffer never
shows this mode. When one takes longer, the buffer is shown straight
away with `loading <file>…` along its top, in `loading-mode`, and the
text fills in when it lands; the mode goes with the headerline.

| | |
|---|---|
| Activates on | a file still being read, or one whose read failed |
| Contributes | ``ReadOnly`` |

## Read-only, and why

Until the file is read, the buffer's text is not the file's, it is
empty. Writing it back would empty the file. So while the mode is on,
typing, the operators (`x`, `dd`, `cw`, `p`) and `:w` are all refused.

If the read **fails**, the buffer says so in its headerline and stays in
`loading-mode`, still read-only, so the empty text can never be saved
over a file that is there but unreadable. `:e!` tries the file again.

## Moving into a file still loading

A jump into a file that is still being read, such as a picker result or
go-to-definition, lands on its line when the text arrives. You do not
need to repeat it.

## Reading a file again

`:e!` on a file whose buffer is already open re-reads it into the same
buffer. While that read is out, the old text stays on screen,
read-only, with `reading <file> again…` along its top. If the new read
fails, the old text is kept and becomes editable again.
