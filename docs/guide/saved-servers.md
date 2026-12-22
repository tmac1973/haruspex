---
title: Saved servers
description: The remote model servers Haruspex remembers, with each one's key and each model's context size, and how to rename, edit, forget or remove them.
---

# Saved servers

Haruspex remembers every remote model server you connect to in Settings → Inference, so switching between them doesn't mean typing a URL, a key or a context size again. Settings → Inference → Saved servers lists them while **Remote server (advanced)** is the backend.

## What is saved for a server

A server is saved the first time **Probe connection** reaches it. For each server Haruspex keeps:

- its URL, and a name if you give it one (unnamed servers show their host, such as `box:3000`);
- the API key it uses, chosen by name from Settings → API keys;
- each model you have used on it, with its context size and whether it takes images when known. A llama.cpp server takes images only when it was started with a projector (`--mmproj`);
- how each model reasons: **Model defaults**, **Off** or one of its own effort levels, picked in the list by the model. A probe never changes it, and **Probe connection** updates the levels of every saved model it lists.

The server and model in use are marked **Active**. A model that takes images is marked **Vision**.

## Switch to another saved server

In Settings → Inference → Saved servers, press **Use** on a model's row. That server and model become active, marked **Active**, and the server's key and the model's saved context size come back with them. A server with no saved models yet has no **Use**: pick it from **Server URL** and press **Probe connection** to save its model.

You can also pick the server from the **Server URL** list and its model from **Model**, which lists the models saved for it before you probe. If the server doesn't have your current model saved, the model you used there last is picked. To add a server, pick **Another server…**, type its URL and press **Probe connection**.

In a job's, chain stage's or Code session's model, choose **Remote server**. **Saved servers** lists every saved model with its server; press **Use** on one to pick both. The **Server URL** and **Model** lists below it offer the same servers and models, and **Another server…** for a new one.

## Add Amazon Bedrock

In Settings → Inference → Inference backend → Remote server (advanced), enter `https://bedrock-runtime.<region>.amazonaws.com` (for example `https://bedrock-runtime.us-west-2.amazonaws.com`), pick a Bedrock API key under **API Key** and press **Probe connection**. A key is always required.

**Model** lists the models in that Region that serve chat completions, each under the ID a request needs: a model's own ID, or an inference profile's (`us.…`, `global.…`) for a model that only runs through one. Image support is filled in; Bedrock reports no context size, so enter it.

If the key's policy doesn't allow `bedrock:ListFoundationModels`, the server is still saved and you type the model ID. Models that only speak Bedrock's own APIs, Anthropic's among them, are not listed and can't be used.

## Add the Anthropic API

To run Claude models, enter `https://api.anthropic.com` in Settings → Inference → Inference backend → Remote server (advanced), pick an API key from the Claude Console under **API Key**, and press **Probe connection**. **Model** lists the Claude models your key can use, with their context size, image support and effort levels, and the **Reasoning** list by each model picks among them (see the `models` page).

Calls are billed to your Console account; Code sessions and job cost caps count them at Anthropic's list prices. A session shows **$?** when Haruspex has no price for the model. A Claude Pro or Max subscription can't be used here, only a Console key. Current Claude models always think a little: turning **Reasoning mode** off sends the lowest effort. Camera frames and sound never go to it.

## Where a context size came from

Each model row says where its size came from:

- **Probed**: the server reported it.
- **Typed**: you entered it, here, in Settings → Inference, or in a job's, chain stage's or Code session's model.
- **Not set**: neither. Haruspex uses the size in Settings → Inference.

A typed size is kept when Haruspex checks the server on its own, for example when you pick another model. Only pressing **Probe connection** replaces it with what the server reports.

## Edit a server

Press **Edit** on a server to give it a name or choose another key. Press **Done** to close the row. A new key applies to every request to that server, including jobs that leave their key blank.

## Change or forget a model's size

Type a new size in a model's row and press Enter or click away. It is saved as typed. Empty the field to clear it.

**Forget** removes everything saved for that model on that server. The next probe learns it again.

## Remove a server

Press **Remove** and confirm. The server and everything saved for its models go. Removing the active server leaves the Server URL empty until you pick or enter another.

Jobs, chain stages and Code sessions that name the server keep their own settings. Where they left the context size, vision or key blank, they took it from the saved server; after it is removed they use Settings → Inference instead, and send no key. See the `jobs` page.

## What it doesn't do

- OpenRouter is not listed. Its key is chosen in Settings → Inference when **OpenRouter (cloud)** is the backend.
- Image, video and music servers are not saved here. They keep their own settings in Settings → Image generation, Settings → Video generation and Settings → Music generation.
- Saved servers stay on this computer and are not synced to your other computers.
