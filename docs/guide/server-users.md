---
title: Users on a server
description: Give the people who share a haruspex-server their own sign-in and settings, choose who administers it, and what that does and doesn't keep apart yet.
---

# Users on a server

haruspex-server, the version of Haruspex with no window that runs on a home server, can have users. Each person signs in from a browser with a name and password. The desktop app has no users: it is yours alone.

## Turn on sign-in

Add the first user, either from the command line (`haruspex-server add-user NAME`, with the server stopped) or in Settings → Users from an administrator's browser. The first user is always an admin, and the devices added so far become theirs.

From then on everyone signs in. "These computers" and "My whole network" in Settings → Remote control let nobody in, and `--pair` is refused. A server always keeps at least one admin, so sign-in can't be turned off again from a browser.

## Add, change and remove users

Settings → Users is there for admins only.

- **Add a user…**: a name and a password of at least 8 characters.
- **Admin**: admins change settings, add and revoke devices, manage users, and get the Shell tab as the server's own account. The last admin can't be unticked or removed.
- **Shell** (for people who aren't admins): **Off**, **Sandboxed** (a terminal that sees only their folders) or **Own login** (their own account on the server, over ssh, which asks for that account's password). Own login needs sshd on the server and the login's name.
- **New password…**: signs that person out of every browser.
- **Remove**: signs them out, revokes their devices, and stops their jobs, terminals and turns. Tick **Delete their data too** to delete their chats, notebooks, jobs, memories, pictures and saved passwords as well; their folder under `/srv/haruspex` stays.

The command line does the same: `haruspex-server users`, `add-user NAME --admin` and `reset-password NAME`.

## Sign in and out

Open the server's address and enter your name and password. A sign-in lasts 30 days from the last time you opened the page. **Sign out** is the arrow at the top right. Ten wrong passwords in a minute from one address block it for the rest of the minute.

**Use a token or invite code** under the form signs in a device with its token, or a guest with an invite code.

## Devices

In Settings → Remote control each device belongs to a user and shows their name. **Belongs to** picks whose a new device is; it signs in as that person, with what they may do.

## Your folders

If you aren't an admin, you work only in your own folders. Each person has one on the server, named after them (under `/srv/haruspex` unless the admin chose another place). An admin can add more in Settings → Users → Folders…. The folder picker, its **New folder**, and the working folders of chats, Code sessions and jobs, stay inside them. Admins can pick any folder.

## What people who aren't admins get

Chat, Code, Notebooks, Jobs and Home, each with their own chats, sessions, notebooks, jobs and memories. Only admins install Python packages. If an admin gave you a shell in Settings → Users → Shell, the agent in Code and your jobs run commands too, sandboxed like a sandboxed terminal and only in your folders. Set the name and email on your commits with `git config --global user.name` and `user.email` in your terminal. Without a shell neither can run commands, so an autonomous coding job stops at its first command; it reads and edits files and runs Python in its sandbox instead. **1×** in Jobs holds each person to one run, and the model serves everyone in turn, so one person's jobs don't hold up anyone else.

The Shell tab's terminal is there if an admin gave them one in Settings → Users → Shell. A sandboxed terminal starts in their own folder, can change only their folders, and can't see the server's data or anyone else's folders; it can reach the network. An own login terminal is their account on the server. Nobody else, admins included, can see or type into someone's terminal. The Shell tab's assistant is there with a sandboxed terminal, and works only in your own terminal and folders. It isn't offered with an own login terminal.

## MCP servers: shared and your own

An MCP server's tools act as the account it was set up with. People who aren't admins get only the servers an admin ticked **Everyone** under **Available in** (Settings → MCP servers), and their own. Share only a server whose account you would hand to everyone.

If you aren't an admin, **Add a remote server** there adds one of your own: an address at a public host, with a token or a **Sign in**. Nobody else sees or uses it. The catalog stays with admins.

## Your own settings

Everyone has some settings of their own, in Settings → General (theme, highlight color, reply format, the Home and Notebooks tabs), Settings → Chat and Settings → Code (the additional system prompt, max steps, Code helpers), Settings → Memory and Settings → Notebooks. Controls that apply to the whole server are greyed out for people who aren't admins.

Email and calendar accounts are yours alone: add them in Settings → Integrations. Nobody else sees them or their passwords. Accounts that were set up before the server had users now belong to the first admin.

Until you change one, it follows the server's. When an admin changes the look, the tabs, step limits, thinking, memory or the voice, that becomes the default for everyone who hasn't chosen their own. An admin's system prompts stay theirs.

## What it doesn't do yet

- Fully sandbox people. A sandboxed command still runs as the server's own account, and so do MCP servers. Give accounts only to people you would share one login with.
- Give each person their own API keys, or MCP servers that install on the server. Only admins add those, and share each with everyone or nobody.
- Add email or calendar accounts: Settings → Integrations doesn't work in a browser yet.
