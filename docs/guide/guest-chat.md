---
title: Guest chat
description: Let other people's phones and devices on your local network chat with your Haruspex through a browser link or QR code, what guests can do, and the security limits.
---

# Guest chat

Guest chat serves a small chat page on your local network, so another device can chat with your Haruspex using your computer's GPU. It is off by default. Guests need only a browser, so phones and tablets work.

It is useful when your main machine is busy with something else, like a game, and you want to ask a question from another device.

To use your own Code sessions from another computer instead, see the `remote-control` page.

## Turn it on

1. Open Settings → Guest chat.
2. Turn on **Let people on your network chat with this Haruspex**.
3. Choose **Who can connect** (below).
4. Share **The link to share**: click **Copy**, or let the other person scan the QR code.

The page uses HTTPS with a certificate Haruspex makes itself, so the guest's browser warns the first time that the connection is not private. They can continue if the fingerprint the browser shows matches Settings → Guest chat → **Certificate**. The browser remembers the answer. It is the same certificate as Settings → Remote control uses.

The page uses Remote control's port (8788 unless Settings → Remote control → Advanced → **Port** says otherwise), and turning guest chat on opens that port to your network, even with Remote control off. On Windows, the firewall asks the first time whether to allow Haruspex on your network; say yes, or nobody can connect. On Linux and macOS you may need to open that port yourself.

If there is no link, your computer has no network address: it is probably offline, or on a network that does not let devices reach each other.

## Reach it by another name, such as a VPN's

If devices reach your computer by a name other than the one Haruspex shows (for example a NetBird or Tailscale DNS name), enter it in Settings → Guest chat → **Link address**. Links and QR codes then use that name, and the page accepts it. IP addresses always work. A VPN address (like 100.64.x.x) isn't part of **My whole network**; list the device under **These computers**, or use the link.

## Who can connect

- **People with the link**: only someone you give the link (or its QR code) to. This is the default.
- **These computers**: the computers and phones you list, by name or IP address, chat without the link. Names are looked up on your network, so a device whose address changes keeps working; the list shows where each name points, or "not found".
- **My whole network**: any device on your local network chats without the link. Only for a network you trust.

With either of the last two, open the address shown under **Open on the other device** on that device, or scan its QR code. The link still works in every mode, for anyone else: it is under **Link for other devices**, with **Rotate link**. Changing this doesn't disconnect anyone already chatting, but a device let in without the link loses access as soon as it is no longer allowed.

These settings are separate from Settings → Remote control → **Who can connect**: listing a computer in one doesn't let it into the other. A computer Remote control lets in stays the owner, even after opening the guest link.

## What guests can do

Guests open the link, give a name (or **Skip**), and chat. They can:

- ask questions, and the assistant can search the web and read web pages for them;
- answer the assistant's clarifying questions on their own screen;
- stop an answer with **Stop**, and start over with **New chat**;
- hear an answer with **Listen**, if text-to-speech is set up on your computer.

Guests use whichever model your Haruspex is running.

## What guests can't do

Guests get web tools only. They cannot read or write files on your computer, run commands, use the shell, or reach your email, calendar or MCP servers. No wording of a prompt changes that.

Their chats are never added to your memory, so nothing a guest says becomes something the assistant remembers about you.

A guest's questions share your computer's model with you, so a busy guest can slow your own chats. Up to 8 guests can be connected at once, and the total number of messages per minute is limited.

## See and manage who is connected

Settings → Guest chat lists who is connected and what each guest is asking right now. Each guest's full conversation is saved on your machine and appears in your sidebar under their name.

- **Disconnect** removes one guest.
- **Rotate link (cuts off everyone using the old one)** makes a new link. Anyone using the old link is cut off and needs the new one.
- Turning guest chat off lets no guest in; Remote control is unchanged.

Guests are answered with the Haruspex window closed to the tray, too (see the `tray` page).

## Security notes

- Anyone on your network who has the link can chat with your Haruspex. The link contains a long secret, so treat it like a password. With **These computers** or **My whole network**, those devices need no link at all, and nor does any program or web page running on them; **Rotate link** doesn't cut them off. Web pages on other sites still can't use guest chat: requests must come from the page itself and name this computer.
- Opening the link swaps the secret for a cookie and drops it from the address bar, so it isn't kept in the browser's history or in a bookmark or home-screen shortcut. The cookie lasts 30 days, then the guest needs the link again. **Rotate link** cuts off every cookie too.
- Traffic is encrypted (HTTPS). A link from before guest chat moved to Remote control's port (port 8787) no longer works: share the new one.
- Use guest chat on networks you trust, such as your home network, not public Wi-Fi: anyone who gets the link can use it.
- It works on your local network only. Haruspex does not make it reachable from the internet.
