---
title: Models & servers
description: Run the assistant on your own model servers and move between them.
---

## Switch between your own servers without re-entering sizes

Connect Haruspex to each server you run once. It remembers each one's key and every model's context size, so moving between them is a pick from a list.

Tab: Settings → Inference
Required settings: Settings → Inference → Inference backend → Remote server (advanced)

Prompt:

> Summarise the open notebook's sources in five bullet points.

Example output:

Press **Use** on a model under another server in Settings → Inference → Saved servers and the same prompt runs there, with that model's saved context size. Settings → Inference → Saved servers shows each server's models, marked Probed or Typed, with **Use**, **Edit**, **Forget** and **Remove**.
<!-- media: Settings → Inference → Saved servers with two servers and their models -->

Read more: saved-servers, models

## Run the assistant on Amazon Bedrock

Point Haruspex at your Region's Bedrock endpoint with a Bedrock API key and pick from the models your account can chat with there.

Tab: Settings → Inference
Required settings: Settings → Inference → Inference backend → Remote server (advanced)

Prompt:

> Which of my open issues should I fix first, and why?

Example output:

After **Probe connection** on `https://bedrock-runtime.us-west-2.amazonaws.com`, Settings → Inference shows **Detected: Amazon Bedrock** and **Model** lists IDs such as `openai.gpt-oss-120b-1:0` and `us.openai.gpt-5.5`. The prompt then runs on the one you pick.
<!-- media: Settings → Inference after probing Amazon Bedrock, with the Model list open -->

Read more: saved-servers, models
