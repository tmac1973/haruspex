---
title: Google Workspace
description: Let the assistant read your Google Drive, Docs, Sheets, Slides, Calendar, Tasks, Contacts and Gmail through Google's own MCP servers, with one sign-in.
---

# Google Workspace

Google runs MCP servers for Drive, Docs, Sheets, Slides, Calendar, Tasks, Contacts and Gmail. Haruspex adds them from one card in the catalog, with one sign-in for all of them. Nothing is installed: the servers run at Google.

## Add Google Workspace

1. Go to Settings → MCP servers → **Add from the catalog**, find **Google Workspace** and click **Add**.
2. Tick the products you want. All but Gmail are ticked to begin with.
3. Choose **Read only** or **Read and edit**, then click **Add**.

Each product gets its own card, with its own tools, and each shows **Sign in**.

To add a product later, such as Gmail, click **Add another** on the same card and tick only that one. It joins the sign-in you have: its card shows **Sign in**, and signing in there asks Google again for everything, the new product included.

## Make a Google client for yourself

Google doesn't let apps sign in to these servers on their own, so you make a client that works only for your Google account. It's free, and Google doesn't check it.

1. On any of the cards, click **Sign in**. Haruspex opens **Your own app**.
2. Click **Make a desktop client**. In Google's page, choose **Desktop app** and keep **Use this client for an AI-powered agent** ticked. Google makes a Cloud project for it if you have none.
3. Download the client's JSON file, then choose it under **Client JSON file** and click **Save**.

The client must be a desktop one. A web client's file is refused, since its sign-in would fail.

## Sign in

Click **Sign in** on any of the cards. Your browser opens Google's page, which lists what Haruspex asks for; approve it. Every product you added signs in at once and starts. The sign-in renews itself.

**Sign out** on any card signs out all of them, and ends Haruspex's access at Google. **Remove** takes away one product; the sign-in stays while another product uses it, and ends with the last one.

## What each choice allows

- **Read only** asks Google for read-only access to each product. Only tools that read are on.
- **Read and edit** asks for full access to each product you picked, Drive included. For Gmail that means sending, labelling, trashing and making filters. Tools that change things, like editing a document or sending a message, are still off at first, and ask before they run when you turn them on.

To change your choice, remove the products and add them again.

## What it doesn't do

- Google Chat isn't in the card.
- Gmail here is apart from Settings → Integrations → Email (see the `email` page), which works with any mail account and shows you a draft before anything is sent. You don't need both for one Gmail account.
- Mail people send you reaches the assistant when it reads your inbox, the same as a file a stranger shares.
- With **Read only**, a tool that changes things fails even when you turn it on.
- The servers run at Google: what the assistant gives their tools goes to Google, parts of your conversation included.
- Files other people share with you show up too, and the assistant reads them like your own. A stranger can share a file with anyone, so treat what it says with care.
- Contacts only reads. It finds your own contacts, not your organisation's directory, and gives back each one's name and email address only: Google's server returns no phone numbers or postal addresses. For those, add your contacts as a CardDAV account (see the `integrations` page).
- Home's meetings card doesn't read Google Calendar through this card. Give it Google Calendar's secret iCal address under Settings → Integrations → Calendar & Contacts (see the `integrations` page). Sign in with Google is no longer offered there.
