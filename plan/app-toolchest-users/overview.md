# App Toolchest for Server Users — Project Overview

This is the haruspex half of a two-repo project. The App Toolchest half, with the shared problem, goals and success criteria, is `plan/network-mode/` in https://github.com/tmac1973/app-toolchest. It adds an HTTPS network mode, which phase 01 here connects to.

## Problem

Haruspex can deploy projects to App Toolchest, but only from the same machine in practice, and on `haruspex-server` only for admins. The one App Toolchest sign-in can create and publish every app, so other users don't see **Deploy to**. People who share a server are the ones who gain most from a place to put their code online.

## Goals

- Haruspex, on the desktop or in a container, connects to an App Toolchest on another machine whose certificate comes from its own authority. A person compares a fingerprint once.
- An admin gives chosen users **May deploy**. They create, preview, publish and roll back their own apps.
- Nobody but an admin reaches another user's app: not through the interface, a direct call to the server, the agent's tools or git.
- A user without Shell access can deploy. Haruspex commits and pushes for them.
- An admin sees who owns which app, and can give an app to someone else.

## Non-goals

- Accounts in App Toolchest, or a sign-in per haruspex user.
- Sharing an app between users.
- Raw container commands (`app_exec`) for users who aren't admins.
- Installing npm packages for a user without Shell access.
- Turning off certificate checks, for this or any other server.
- Deploying projects in WSL from a browser, or from a session on another computer.

## Users & primary flow

1. An admin connects App Toolchest in Settings → Code, compares the certificate's fingerprint and signs in.
2. In Settings → Users, the admin ticks **May deploy** for a person.
3. That person starts a session with **Deploy to** set to App Toolchest. The new app is theirs.
4. Their agent edits the code and calls the push tool. The person opens the preview and clicks **Publish**.
5. If the person leaves, the admin removes them. Their sites stay up, and the admin gives the apps to someone else or deletes them on App Toolchest's page.

## Constraints

- The server decides. A check in the browser client is only for show.
- There is one MCP connection, with the admin's sign-in. App Toolchest sees no difference between users.
- `run_command` doesn't exist for users without Shell access, and the command sandbox hides the data folder with the git credentials.
- A user controls the files in their project, including `.git/config` and hooks. Git run with a credential must not follow them.
- Desktop installs and servers without users have no permissions and no limit, and keep working as they do.
- Guide pages stay under 6000 bytes, and several are close to it.

## Success criteria

- A `haruspex-server` container connects to App Toolchest in network mode, both on the same machine and on another one.
- A user with **May deploy** and no Shell access takes a new project to a live site.
- For every deploy command and every App Toolchest tool, a test proves that a user without the permission is refused, and that a user with it is refused for an app that isn't theirs.
- The git token never appears in a user's files, the agent's context, a log or an error.
- Reconnecting App Toolchest, or moving it to a new address, keeps every app's owner.
- The app over the limit is refused before App Toolchest is asked.
- Removing a user, or their permission, ends their access at once, also while App Toolchest is offline.

## Decisions

- **Telling users apart** → One App Toolchest sign-in; haruspex records who owns which app and enforces it.
- **Who may deploy** → Admins always; others when an admin turns on **May deploy**.
- **Publishing** → Users publish and roll back their own apps, with the usual confirmation. The agent asks each time.
- **App limit** → One number for all non-admin users, 5 by default.
- **Removed user** → Apps keep running, git access ends at once, and an admin takes over.
- **Pushing** → Haruspex pushes for users itself. No Shell access is needed, and neither user nor agent sees the token.
- **Certificate** → Haruspex shows the fingerprint and asks once. The certificate is trusted for this one server only.
