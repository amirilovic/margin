# Margin: design brief

Margin is a desktop editor for any file type. Each file type opens in an editor that comes from an extension (Markdown, code, docx, xlsx, pptx, PDF, images, diagrams). Every open file gets its own chat in the margin, with whatever coding agent the user picks (Claude Code, Codex, OpenCode, Gemini CLI, any ACP agent). The agent sees the file, the selection and the editor's state, and edits the file through one shared edit contract that every editor implements.

Built in Rust with GPUI (the UI framework from Zed). Builds on earlier work on an editor trait and a selection format for editors that run as separate processes.

## Screens to design

1. Main window: file tree on the left, an open file in the middle (tabs across the top), the file's chat in the right margin. Show a Markdown file with a selection the chat refers to.
2. The same window with a spreadsheet (xlsx) open, and the agent proposing a change that is shown as a reviewable diff in the sheet (accept / reject).
3. Agent picker: choosing the agent and model for a file's chat, with installed ACP agents listed.
4. Extensions: browsing and installing file-type editors.
5. Empty state / first launch: open a folder, pick a default agent.

## Constraints

- Desktop, macOS first. Native-feeling, quiet, dense, keyboard-first, like Zed. Light and dark.
- The chat belongs to the file: switching tabs switches the chat.
- Use plain sentence-case labels.
