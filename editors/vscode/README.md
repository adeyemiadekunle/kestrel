# Kestrel for Visual Studio Code

[Kestrel](https://github.com/kunemi-group/kestrel) is a coding agent for any model: Claude, GPT, Gemini, Grok, models on your own computer and others. This extension puts it in a view beside your code.

- Ask about the project, or say what to change. Kestrel reads and edits files, and runs commands.
- See each change in the chat, and choose **Compare** to see it in VS Code.
- Allow or deny what needs your approval, in the message box. Questions of the model are there too, and with Kestrel 0.11.0 or newer you can answer them in your own words.
- Select code in the project to ask about it. Its file and lines show in the message box, and the code goes with your next message, unless you remove it there. To add more than one part, choose **Add the Selection to the Chat** from the menu of each. You can add files and paste images too.
- A chat begins in **Manual**, where Kestrel asks before it changes a file or runs a command. Choose **Accept edits** or **Auto** in the message box to let it do more, or set `default_mode` in [the settings of Kestrel](https://github.com/kunemi-group/kestrel#settings) for all chats. This needs Kestrel 0.14.0.
- Choose the model below the message box, and go on with earlier chats. You can also rename, archive and delete them in the list.
- See below the message how much of the context is left, before Kestrel replaces older messages with a summary. Choose it to see what fills the context, and to make room now. This needs Kestrel 0.11.0 or newer.
- Work in all folders of the window in one chat, and see when a background command has ended. This needs Kestrel 0.11.0 or newer.
- Below each of your messages, copy it or go back to before it, to change it and send it again. Kestrel can undo its changes to files since then.
- Type `/` for commands, such as `/undo` and `/review`.
- Let it suggest code while you type, if you want that.

## Set it up

1. [Install Kestrel](https://github.com/kunemi-group/kestrel#install). The extension does not contain it.
2. Open a folder, and then Kestrel in the bar at the side.
3. Choose **Sign In** in the menu **···** of the chat, and then who provides your models. For ChatGPT, you sign in with your browser. For the others, you paste an API key, which is saved where your computer keeps passwords and never in the project. This needs Kestrel 0.14.0; before it, run `kestrel` once in a terminal.

It works on macOS, Linux and Windows, also with WSL, SSH and containers. Install Kestrel where the project is. It does not work in VS Code for the Web (`vscode.dev`), which cannot run programs.

## Suggestions

They are off at first, as they send code to a model, and cost money, each time you stop typing. To turn them on, with Kestrel 0.11.0 or newer:

1. Choose a model for them in [the settings of Kestrel](https://github.com/kunemi-group/kestrel#suggestions-while-you-type), such as `suggestion_model = "deepseek/deepseek-flash"`. A model made for code completion is the fastest.
2. Run **Kestrel: Turn Suggestions On or Off** in the Command Palette, and then **Kestrel: Restart Kestrel**.

`Tab` takes a suggestion, and `Escape` hides it. They come for files of the project that the chat is about. The model gets the code around the cursor, and parts of the files that you were in before.

## Keys

| Key | What it does |
|---|---|
| `Enter` | Sends the message, or lets it wait for the end of the current work |
| `Shift+Enter` | Starts a new line |
| `Escape` | Stops the work |
| `1` to `9` in an empty message, while Kestrel asks | Answers a question with that choice. An approval takes `Enter` too |
| `↑` in an empty message, while Kestrel asks | Goes to the answers, and the arrow keys go through them |
| `↑` in an empty message | Brings back the last one, then those before it, also from other chats and the terminal |

## Settings

| Setting | What it does |
|---|---|
| `kestrel.path` | The full path of the program, if it is not found by itself |
| `kestrel.arguments` | Options for the program, such as `["--mode", "accept-edits", "--max-cost", "5"]` |
| `kestrel.saveFiles` | Saves the changed files of the project before each message, as Kestrel does not see changes that are not saved. On unless you turn it off |
| `kestrel.suggestions` | Suggests code while you type. Off unless you turn it on |

A project cannot set the first two, nor the last. Everything else comes from [the settings of Kestrel](https://github.com/kunemi-group/kestrel#settings).

To keep files of a project from Kestrel, name them in [its settings](https://github.com/kunemi-group/kestrel#files-to-leave-alone), or for the chats of this editor with `["--keep-out", "secrets/"]` in `kestrel.arguments`. This needs Kestrel 0.11.0.

## Privacy

The extension sends nothing itself. Kestrel sends your messages, and what it reads for them, to the model that you chose. With suggestions, it also sends the code around the cursor. [What Kestrel may do](https://github.com/kunemi-group/kestrel#what-kestrel-may-do) tells more.
