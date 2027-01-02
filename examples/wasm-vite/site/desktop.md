Kestrel Desktop is the same agent as in the terminal, in a window. It uses the same sessions, settings and keys, so you can change between the two. Most of this page holds for version 0.4.0. What is marked with * comes with the version after it.

## Install the app

Download the file for your computer from the [latest release](https://github.com/kunemi-group/kestrel-desktop/releases/latest):

| Your computer | File that ends in |
|---|---|
| Mac with an Apple chip | `_aarch64.dmg` |
| Mac with an Intel chip | `_x64.dmg` |
| Windows | `_x64-setup.exe` |
| Linux | `.AppImage` for most, `.deb` for Debian and Ubuntu, `.rpm` for Fedora |

The app is not signed with an Apple or Microsoft certificate yet, so your computer warns you the first time:

- **On a Mac**, open the `.dmg` and drag Kestrel to Applications. Open it once, then go to System Settings, Privacy & Security, and choose **Open Anyway**. If macOS asks whether Kestrel may use its entry in the Keychain, that is where your keys are. Choose **Always Allow**, so that it does not ask each time.
- **On Windows**, choose **More info**, then **Run anyway**. Commands also need [Git for Windows](https://git-scm.com/download/win).
- **On Linux**, install `bubblewrap`, so that commands run in a [sandbox](../docs/#what-kestrel-may-do).

## Your first task

1. Choose **Open a folder**, and the folder of your project. A Git repository is best, as you then see all changes.
2. Choose **Connect a model**. Paste an API key, sign in with ChatGPT, or use a model on your computer with Ollama.
3. Say what you want, such as "Run the tests, and fix what fails", and press `Enter`.
4. Look at what changed under **Review**. If you do not like it, the arrow below the answer takes back the file changes of that turn.

### Projects in Linux on Windows

With [WSL](https://learn.microsoft.com/windows/wsl/install), the app asks whether a project is on this computer or in one of your Linux systems. In Linux, Kestrel uses the Git, the shell and the programs there. Each Linux has keys and settings of its own, so you connect a model there once.

If you have no Linux yet, run this in PowerShell, and then start Kestrel again:

```powershell
wsl --install -d Ubuntu
```

## Write a message

| Type or press | |
|---|---|
| `/` | Commands and skills, such as `/review` or `/compact` |
| `@` | Mention a file of the project |
| `+` | Add images, a file or a command. You can also paste images, or drop them on the message box |
| `Shift` `Enter` | A new line |

### While Kestrel works

You do not have to wait until it is done:

- `Enter` adds your message to the next step, for example to correct it.
- `Tab` keeps the message until this turn is over. Messages that wait are above the message box, where you can change them, remove them or send them now.
- `Esc` stops.

The line in the chat says what it does right now. Click on **Worked for …** to see each step with its input and output. If you are in another program, your system tells you when Kestrel is done or needs your answer.

### When Kestrel asks you

Before something that your [mode](#what-kestrel-may-do) does not cover, Kestrel shows what it wants to do. Choose with `↑` `↓` and `Enter`, or with the number:

- **Yes, allow this time**
- **Yes, and always allow …**, for this session or for good
- **No**. You can write what it should do instead. `Esc` says no without a reason

## What Kestrel may do

Choose the mode below the message box. It holds for this session:

| Mode | Kestrel does without asking | It asks before |
|---|---|---|
| **Auto** | Edit files of the project and run commands | A command uses the network |
| **Accept edits** | Edit files of the project | It runs a command |
| **Manual** | Read files and search | It edits a file or runs a command |

New sessions start with **Auto**. To change that, go to **Settings > Permissions** (in version 0.4.0, **General**).

Commands run in a sandbox. They can change files only in the project and in temporary folders, they cannot read folders with keys such as `~/.ssh`, and they have no internet until you allow it. [What the sandbox does on each system](../docs/#what-kestrel-may-do)

### The internet and local servers

These are in **Settings > Permissions**:

- **Read websites and search** (in version 0.4.0, **Web access**) lets Kestrel look things up. It asks before it opens a website that is not in the list of allowed ones. For a website with all its parts, write `*.python.org`.
- **Local servers** lets commands open ports, for example to start your website. They can then also reach other programs on your computer, such as a database.

### Commands that you decided about

Kestrel saves a command if you choose to always allow it. The list is in **Settings > Permissions**, where you can also add one yourself and choose **Always allow**, **Always ask** or **Never allow**. A `*` stands for anything that follows: `npm install *` covers `npm install react` too.

### Settings of a project

A project can come with settings that start programs or allow more. Kestrel names them and leaves them out until you choose **Trust these settings**. Read its `kestrel.toml` first.

## Sessions

Each conversation is a session, with its own model and mode. Several can work at the same time: the sidebar shows which ones work, and a dot which ones wait for you.

Right-click a session, or use its `⋯`, for this:

| | |
|---|---|
| **Pin** | Keeps it at the top |
| **Rename** | Gives it another name |
| **Fork** | Goes on in a copy. The first one stays as it is |
| **Add folder** | Lets Kestrel work in another folder too, such as the service behind a website |
| **Move to project** | Puts the conversation in another project. Files stay where they are, and you can no longer undo what Kestrel changed until then |
| **Export** | Saves the conversation as a Markdown file |
| **Archive** | Takes it out of the list. It is then in **Settings > Data** |
| **Delete** | Removes the conversation for good. Your files stay as they are |

### Go back

Below each of your messages are buttons to copy it, to change it and send it again, and to go back to before it. If you go back, the conversation as it was stays in the list as a copy. You choose whether the file changes since then go back too.

To undo only files, use the arrow below an answer for the last turn, or the one beside a file for that file. `/redo` brings back what was undone last.

### Work on two things at once

Two sessions in one folder can get in each other's way. **New session in isolated worktree**, in the sidebar, gives a session its own copy of the project on its own Git branch. When it is done:

- **Merge** puts its changes into your project.
- **Discard** deletes the copy and its branch, with everything that you have not merged. Kestrel asks first.

## The side panel

Open it beside the conversation, and choose what it shows:

| | |
|---|---|
| **Changes** | What is different in the files |
| **Files** | The files of the project, to read |
| **Terminal** | Your own commands. It is not a full terminal, so programs such as `vim` do not work in it |
| **Running** | Sub-agents and long commands, such as a server, with what they write. You can stop commands there. In version 0.4.0, it is called **Backgrounds** |
| An address | A web page, such as `localhost:3000`. It is separate from your browser and its sign-ins |

## The context and the cost

A model can only keep so much in mind. The ring below the message box shows how much room is left. Click on it to see what fills it, and what the session costs. Kestrel summarizes older messages by itself when it gets full. `/compact` does that at once, which is best before you start on something else.

To limit what you spend, set an amount for each session, day or month in **Settings > General**. When it is reached, Kestrel stops and says so.

## Settings

Open them with `⌘,` on a Mac, and with `Ctrl+,` on Windows and Linux.

| | |
|---|---|
| **General** | Theme, how much the model thinks, cost limits, and whether Kestrel checks the code that it edited |
| **Projects** | All projects, and the extra folders that Kestrel can use in each |
| **Models** | The model for new sessions, providers with their keys, and models of your own |
| **Permissions** | What Kestrel may do, the internet, and your commands |
| **Integrations** | GitHub, GitLab *, MCP servers and plugins |
| **Skills** * | The skills that are there, and adding your own |
| **Memory** | What Kestrel remembers about a project, or about all |
| **Data** | Where sessions and settings are, the cost history, and archived sessions |
| **About** * | The version, updates, and where to report a problem |

\* Not in version 0.4.0. Updates are in **General** there.

### Connect a model

Go to **Settings > Models**. Keys are kept where your system keeps passwords, such as the Keychain of macOS. For OpenAI, you can use an API key or sign in with ChatGPT. If you have both, choose there which one is used.

The button below the message box changes the model of a session. `⌘K` or `Ctrl+K` finds one too.

## Skills, MCP servers and plugins

These three add to what Kestrel can do:

| | What it is | Example |
|---|---|---|
| **Skill** | Instructions for one kind of work. It runs nothing by itself | How to review code |
| **MCP server** | A connection to another program or website, which gives Kestrel tools | Read issues in Linear |
| **Plugin** | A package with several of these: skills, commands, tools, hooks and MCP servers | All that your team uses |

### Use a skill

Kestrel uses a skill by itself when your message fits it. To start one yourself, type `/` and its name.

To add one *, go to **Settings > Skills** and enter `owner/repo` for GitHub, another Git address, or a folder. You see what a skill says before you add it, and choose whether it is for all projects or only this one. Skills made for Claude Code work too.

### Add an MCP server

Go to **Settings > Integrations**, and choose **Add server**. Enter the address of one on the web, or the command that starts one on your computer. [More about MCP servers](../mcp/)

### Install a plugin

Choose **Install plugin** there, and enter a folder or a Git address. A plugin can start programs, so what it brings stays off until you trust it. Plugins made for Claude Code do not work, but you can add their skills under **Skills** *.

### Connect GitHub or GitLab

Kestrel uses GitHub's program [`gh`](https://cli.github.com) for issues and pull requests, and GitLab's [`glab`](https://gitlab.com/gitlab-org/cli) * for issues and merge requests, also on a server of your own. Install the program, then connect it in **Settings > Integrations**. If you disconnect it there *, you are signed out of that program in your terminal too.

## Keyboard shortcuts

| | Mac | Windows and Linux |
|---|---|---|
| Find commands, sessions and files | `⌘K` | `Ctrl+K` |
| New session | `⌘N` | `Ctrl+N` |
| Open a folder | `⌘O` | `Ctrl+O` |
| New tab in the side panel | `⌘T` | `Ctrl+T` |
| Terminal | `⌃` and the backtick key | `Ctrl` and the backtick key |
| Show or hide the sidebar | `⌘B` | `Ctrl+B` |
| Settings | `⌘,` | `Ctrl+,` |

## Updates

The app asks GitHub for a new version by itself, and sends nothing about you. You see what is new, and it only installs when you agree. To turn this off, or to look yourself, go to **Settings > About** * (in version 0.4.0, **General**).

## If something does not work

### macOS asks for the Keychain again

After an update, macOS asks once more whether Kestrel may use its keys. Choose **Always Allow**. If you chose **Deny**, start Kestrel again, and allow it then.

### A command has no internet

That is the sandbox. Kestrel asks you when it notices. To allow a command for good, add it in **Settings > Permissions** with **Always allow** and **With internet**.

### Commands do not run on Windows

Install [Git for Windows](https://git-scm.com/download/win), and start Kestrel again. Do not open your home folder as a project.

### The model does not answer

Press `Esc`, and choose another model below the message box. Free and very new models are often busy.

### Something else

Many answers for the terminal hold for the app too: [if something goes wrong](../docs/#if-something-goes-wrong). Or [open an issue](https://github.com/kunemi-group/kestrel-desktop/issues) with your version, your system and what you saw. Leave out keys and private code.
