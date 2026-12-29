<div align="center">

# 🎻 Agent Orchestra

**Your coding agents in one app, on your own computer.**

Open a project folder, pick an agent, and chat with it while it works in your code.

[![Release](https://img.shields.io/github/v/release/Adeel0-0/agent-orchestra?include_prereleases&label=release)](https://github.com/Adeel0-0/agent-orchestra/releases)
[![CI](https://github.com/Adeel0-0/agent-orchestra/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Adeel0-0/agent-orchestra/actions/workflows/ci.yml)

**[Download](https://github.com/Adeel0-0/agent-orchestra/releases)** · [Get started](#-get-started) · [What it does](#-what-it-does) · [Documentation](#-documentation)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chat-dark.png">
  <img alt="A session: the conversation with the agent in the middle, the files it changed on the right" src="docs/images/chat-light.png">
</picture>

</div>

## ✨ What it does

- **Use the agents you already have.** Codex, Claude Code and Antigravity run with your own subscription,
  without an API key. With an OpenRouter key you can use other models too.
- **See every change.** The changed lines are next to the conversation.
- **Stay in control.** Choose what an agent may do: only read, edit, or everything. Some agents ask you
  first, and you allow or deny it.
- **Keep your project safe.** Let an agent work in a separate copy, then merge the result, open a pull
  request or throw it away.
- **Let agents compete or check each other.** In a *race*, several agents do the same task and you keep the
  best result. In a *relay*, one does the work and another reviews it.
- **Come back later.** Every conversation is saved on your computer and can be searched.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/race-dark.png">
  <img alt="A race: two agents did the same task, and their changes are side by side" src="docs/images/race-light.png">
</picture>

## 🚀 Get started

**1. Set up at least one agent**

| Agent | You need | Set up |
|---|---|---|
| **Codex** | ChatGPT Plus or Pro | `npm install -g @openai/codex`, then `codex login` |
| **Claude Code** | Claude Pro or Max | Install Claude Code and sign in |
| **Antigravity** | Google AI Pro or Ultra | Install the Antigravity CLI and run `agy` once to sign in |
| **OpenRouter** | An OpenRouter account with credit | Run Orchestra with `openrouter-key` in a terminal and type your key |

**2. Download Orchestra** from the [releases page](https://github.com/Adeel0-0/agent-orchestra/releases). It is one file for Windows, Mac or Linux, with
nothing to install.

- **Windows:** double-click it. If Windows warns you because it isn't signed, choose **More info**, then
  **Run anyway**.
- **Mac and Linux:** the release page has the two or three commands you need.

**3. Open a project.** Orchestra opens in your browser. Choose **Open folder**, paste the path of your
project and write what you want done.

Keep the terminal window open while you work: closing it, or Ctrl+C, stops Orchestra and its agents. After
reloading the page you have to start Orchestra again.

> [!NOTE]
> This is an early version. It was tried by hand on Windows with Codex and Claude Code. On Mac and Linux
> only automatic checks were run. An installer for Windows, with a window of its own, comes with
> the next release.

## 🔐 What an agent may do

| | Read only | Edit (usual) | Full |
|---|---|---|---|
| **Codex** | Reads, never asks | Edits files; asks before what it doesn't know is safe | Everything, without asking |
| **Claude Code** | Reads, never asks | Edits and runs commands; its own safety check blocks risky ones | Everything, without asking |
| **Antigravity** | Reads, never asks | Edits, and runs commands in its sandbox | Everything, without asking |
| **OpenRouter** | Reads, asks before the rest | Edits; asks before commands | Edits and commands, without asking |

**Full** also reaches outside the project folder. Your OpenRouter key is kept in your system's password store, never in a file. Orchestra's page and server can
only be reached from your own computer. What you ask an agent goes to that agent's company, as it does without
Orchestra. More: [what each level means exactly](docs/COMMAND-LINE.md#chat).

## 📚 Documentation

- [The app](docs/WINDOW.md): shortcuts, sessions, settings
- [From the terminal](docs/COMMAND-LINE.md): chat without the browser, all access levels
- [Several agents in one folder](docs/COORDINATION.md): locks, handoffs, automatic checks and commits
- [OpenRouter](docs/OPENROUTER.md): models, keys, tools
- [Local API](docs/LOCAL-API.md): build your own page or tool on top
- [Building and testing](docs/DEVELOPMENT.md): for working on Orchestra itself

## 📜 License

MIT License. Created by Syed Mohammad Adeel.
