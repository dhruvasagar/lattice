---
summary: "llm-system-mode: the system prompt in an ordinary buffer. :w or C-c C-c applies it to the session and closes the buffer, :q! or C-c C-k discards. Nothing is written to disk."
related: [llm, llm-chat-mode, system, prompt, form-mode]
---

# llm-system-mode

`:llm-system` opens the system prompt of the current session in a normal buffer,
with the full editing grammar. A prompt that names a file shows the path.

| Command | Effect |
|---|---|
| `:w`, `C-c C-c` | Apply the text to the session and close the buffer. No file is written. |
| `:q!`, `C-c C-k` | Discard. The session is unchanged. |
| `:q` | Close, if you have typed nothing; otherwise refused. |
| `:w <path>` | Write a copy to `<path>`, as in vim. |

The buffer is a [form](help:form-mode): closing it always returns to the buffer
you opened it from, never closes your window.

An empty buffer clears the override. With a line range (`:3,9llm-system`) the lines seed the
buffer. See [`llm`](help:llm) for the other ways to override a setting.
