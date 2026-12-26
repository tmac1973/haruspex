---
title: Email, calendar & home
description: Home cards for important email and your inbox, meetings, weather and news, research by email, your calendar and contacts, MCP servers and your screen.
---

## See only the emails that matter

Add a card to Home that checks your unread inbox and lists the messages that fit your rule, each with a short reason. Each one's ⋯ menu can draft a reply for you to review and send.

Tab: Home
Required settings: Settings → Integrations → Email → add an account

Prompt:

> From my manager, or about invoices

Example output:

The Important emails card lists matching unread messages with their sender, subject and age, and the model's reason under each. Nothing is marked as read.
<!-- media: Important emails card on Home with three messages and their reasons -->

Read more: home, integrations

## Glance at your whole inbox

When the important ones aren't enough, open the full inbox from the card without switching to your mail app. Newsletters and other HTML mail show formatted, with pictures from the web left out until you choose Show pictures, so senders can't tell you looked.

Tab: Home
Required settings: Settings → Integrations → Email → add an account; Home → Add card → Important emails…

Prompt:

> ⋯ → Inbox on the Important emails card

Example output:

The Inbox lists every message newest first, unread ones in bold, with **Show more** for older mail. Click one to read it as it was sent; its **⋯** drafts a reply or moves it to Trash. Opening a message marks it read.
<!-- media: Inbox dialog over Home, and a formatted newsletter open in the reader -->

Read more: email, home

## Find what you told someone

Ask about mail you sent, and the assistant looks in your Sent folder, not just the inbox. It can also read Drafts, Trash, Junk and Archive.

Tab: Chat
Required settings: Settings → Integrations → Email → add an account

Prompt:

> What did I tell Sam about the invoice last week?

Example output:

On Tuesday you replied to Sam that the invoice would be paid by the 30th, and asked him to send a corrected copy with the new PO number. Nothing has come back from him since.

Read more: email

## Ask a question by emailing yourself

Email your own address with a trigger phrase in the subject. Haruspex researches the question on the web and replies in the same thread, with the sources it read.

Tab: Home
Required settings: Settings → Integrations → Email → an account with Allow sending on; Home → Add card → Email requests…

Prompt:

> Subject: Ask Haruspex: best e-bike under £2000 for hills

Example output:

A reply arrives in the thread with the answer and a list of sources at the end. The Email requests card on Home shows the request as **Answered**; click it to read the question and answer.
<!-- media: Email requests card with an Answered request, and the reply in a phone mail app -->

Read more: email-research, home

## See your next meetings and the weather

Add an Upcoming meetings card and a Weather card to Home. Meetings show under Now, Later today and Tomorrow, with Join for video calls; the forecast covers now, today and tomorrow.

Tab: Home
Required settings: Settings → Integrations → Calendar & Contacts → add a calendar, or Settings → MCP servers → Google Workspace with Google Calendar (for meetings)

Prompt:

> Leeds

Example output:

The Upcoming meetings card lists the next 12 hours of events with a **Join** button on ones with a Meet, Zoom or Teams link. The Weather card shows the forecast for the town you looked up, in °C or °F.
<!-- media: Upcoming meetings and Weather cards side by side on Home -->

Read more: home, integrations

## Ask about your calendar

The assistant can list and search your events. Calendar access is read-only, so it never changes anything.

Tab: Chat
Required settings: Settings → Integrations → Calendar & Contacts → add a calendar

Prompt:

> When am I free on Thursday afternoon?

Example output:

On Thursday you have:

- 13:00–13:30 Team sync
- 15:00–16:00 Design review

So you're free 13:30–15:00 and from 16:00 onwards.

Read more: integrations

## Find a contact's details

The assistant looks up contacts in your address books, read-only.

Tab: Chat
Required settings: Settings → Integrations → Calendar & Contacts → add a server account

Prompt:

> What's Sam's phone number?

Example output:

Sam Taylor in your contacts has:

- Mobile: 07700 900123
- Email: sam@example.com

Read more: integrations

## Follow the news you care about

Add a News card with your feeds and interests. Each morning at 7 the model picks the stories that match, each with a one-line summary.

Tab: Home
Required settings: None

Prompt:

> Local politics, Rust, space

Example output:

The News card lists the matching headlines from your feeds, each with a one-line summary. Click a headline to open the story, or use **⋯ → Ask about this** to start a chat about it.
<!-- media: News card on Home with several stories and summaries -->

Read more: home

## Use another app's tools through MCP

Add an MCP server from the catalog, such as Blender, and the assistant can use its tools. Blender needs to be running with its MCP addon.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Blender

Prompt:

> In Blender, add a low table with four legs in the middle of the scene.

Example output:

The assistant calls the Blender server's tools to build the table, asking first for any tool marked "asks first", then says what it added to the scene.
<!-- media: Chat calling Blender MCP tools beside Blender showing the new table -->

Read more: mcp-servers

## Answer a question from an MCP server

Some servers need one more thing partway through a call: which project, how urgent, are you sure. A dialog names the server and asks, and the call carries on with your answer.

Tab: Chat
Required settings: Settings → MCP servers → a server whose tools ask, started

Prompt:

> File a bug in the tracker: the export button does nothing.

Example output:

The tracker's tool asks for what the message left out. The dialog says **Tracker asks**, offers its projects to pick from, then asks how urgent it is, and shows both answers before they go. **Don't answer** tells the server no, and the assistant says the bug wasn't filed.
<!-- media: The question dialog with "Tracker asks" above a list of projects, over a chat -->

Read more: mcp-servers

## Connect a service you sign in to

Add Notion from the catalog, sign in in your browser, and the assistant can search and read your pages. Nothing is installed, there is no key to copy, and the sign-in renews itself. Any other hosted MCP server that signs you in works the same way, added by its URL.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Notion → Add, then Sign in

Prompt:

> Find my meeting notes from last week in Notion and list the action items.

Example output:

The assistant searches your workspace with Notion's tools, reads the notes it finds, and answers with the action items under each meeting's title.
<!-- media: Chat listing action items from Notion meeting notes, beside the signed-in Notion server card -->

Read more: mcp-servers

## Find a file in your Google Drive

Add Google Workspace from the catalog, tick the products you use, and sign in once with a Google client you make for yourself. The assistant can then search your Drive and read your Docs, Sheets and Slides, and look at your Calendar and Tasks. Read only is the default; tools that change things stay off until you turn them on.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Google Workspace → Add, then Sign in

Prompt:

> Find the budget spreadsheet I worked on last week and tell me which line went over.

Example output:

The assistant searches your Drive with Google's tools, reads the spreadsheet it finds, and names the lines that ran over and by how much.
<!-- media: Chat answering from a Google Sheet, beside the signed-in Google Drive and Google Sheets server cards -->

Read more: google-workspace

## Search your Gmail with Google's own server

On the Google Workspace card, tick Gmail and sign in with Google. The assistant can then search your threads and read messages and drafts, with no app password. Gmail starts unticked, since it reads all your mail.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Google Workspace → Add, tick Gmail, then Sign in

Prompt:

> Find the shipping confirmation for my last order and tell me when it arrives.

Example output:

The assistant searches your threads with Gmail's tools, opens the latest confirmation, and gives the carrier, the tracking number and the expected delivery date.
<!-- media: Chat answering from a Gmail thread, beside the signed-in Gmail server card -->

Read more: google-workspace

## See what's on your plate in Linear

Add Linear from the catalog's sign-in servers and approve Haruspex on Linear's page. The assistant can then read your issues, projects, cycles and documents. Tools that change anything stay off until you turn them on.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Linear → Add, then Sign in

Prompt:

> What's assigned to me in Linear this cycle? Group it by project and say which are blocked.

Example output:

The assistant lists your issues with Linear's tools, groups them by project with each one's status, and calls out the blocked ones.
<!-- media: Chat grouping Linear issues by project, beside the signed-in Linear server card -->

Read more: mcp-servers

## Find out what's breaking in Sentry

Add Sentry from the catalog's sign-in servers and approve Haruspex on Sentry's page. The assistant can then search your issues and errors and read their stack traces and breadcrumbs. Tools that change anything stay off until you turn them on.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Sentry → Add, then Sign in

Prompt:

> What are the newest unresolved errors in my main project, and where in the code does each one start?

Example output:

The assistant searches your Sentry issues, reads each one's stack trace, and answers with a line per error: its message, how often it happened, and the file and function it starts in.
<!-- media: Chat listing recent Sentry errors with the file each starts in, beside the signed-in Sentry server card -->

Read more: mcp-servers

## Read GitHub without a token

Add GitHub from the catalog's sign-in servers and approve Haruspex on GitHub's page. The assistant can then search your repositories, issues and pull requests, with no personal access token to create or paste.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → GitHub (sign in) → Add, then Sign in

Prompt:

> Which of my open pull requests are waiting on review, and what is each one about?

Example output:

The assistant searches your pull requests with GitHub's tools, reads the ones waiting on review, and answers with a line each: the repository, the title and what it changes.
<!-- media: Chat listing open pull requests awaiting review, beside the signed-in GitHub (sign in) server card -->

Read more: mcp-servers

## Ask about what's on your screen

Attach a screenshot of the screen, one window or a region with the camera button in the chat box, or let the assistant take one when you ask. It needs a model that reads images.

Tab: Chat
Required settings: Settings → Screen → Let the assistant take a screenshot when you ask it to (only for asking it to take one)

Prompt:

> Take a screenshot of the window I'm using and tell me what this error dialog means.

Example output:

Haruspex asks first, hides while it captures, then answers:

The dialog says the disk is full… Free some space in your home folder, then try again.

Read more: integrations, chat

## Send an answer to someone

Email or print one answer, or the whole conversation, from Chat. You add the recipient and send it yourself.

Tab: Chat
Required settings: Email needs an account with Allow sending on (Settings → Integrations → Email)

Prompt:

> Plan a three-day trip to Lisbon in March for two people who like food and walking.

Example output:

Under the answer, ✉️ opens a Review email window with the subject "Lisbon trip" and the plan as formatted text; **Preview** shows it as it will arrive. A picture Haruspex generated for the plan goes inside the message. 🖨️ opens the answer as a page with the print dialog over it.

Read more: chat-conversations, email

## Email a notebook as a PDF

Ask in Chat, and the notebook goes as an attachment to a draft you check and send.

Tab: Chat
Required settings: An email account with Allow sending on (Settings → Integrations → Email)

Prompt:

> Email the Speakers notebook to sam@example.com as a PDF, with a short note saying it's the shortlist we talked about.

Example output:

A Review email window opens, addressed to sam@example.com, with the note as its text and **📎 Speakers.pdf** under it. Click **Send**, and the assistant says: "Sent to sam@example.com. Attached: Speakers.pdf."

Read more: email, notebook-agents

## Email someone by name

Say who the mail is for, and Haruspex finds their address in your contacts. In Review email, To and Cc suggest contacts as you type.

Tab: Chat
Required settings: An email account with Allow sending on, and a contacts account (Settings → Integrations)

Prompt:

> Email Sam Lee a short note saying the Thursday meeting moved to 3 pm.

Example output:

A Review email window opens addressed to **Sam Lee <sam@example.com>**, with the note ready to send. Had two contacts been called Sam, the assistant would have asked which one first.

Read more: email
