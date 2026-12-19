---
title: Covers from a score
description: Making a song that follows an ABC score, from a file or from a song ACE Music made, so it keeps the tune and changes the style.
---

# Covers from a score

A cover keeps a song's tune and chords and changes everything else: the style, the instruments and the voice. It follows a score in ABC notation. Only a music model that takes a score can make one; today that is ACE Music on llama-toolchest. Its row in Settings → Music generation says "covers from a score".

## Restyle a song ACE Music made

ACE Music writes a score for every song before it makes the audio, and Haruspex keeps that score with the song. Ask for a cover of it:

- "Make that last song a smoky jazz trio."
- "The same tune as a lullaby, on piano."

The cover is as long as the original unless you ask for another length. Give the lyrics again to keep the words, or new ones to change them.

## Follow your own score

Put an `.abc` file in the working folder and name it: "a cover of melody.abc as a folk song with fiddle". Give a length, or the default from Settings → Music generation is used.

## Limits

- The score, the lyrics and the caption together must fit in what the model reads: 64,000 bytes for ACE Music. A score of a 10-minute song is well under that.
- Only songs an ACE Music model made in Haruspex have a score. A song you drop on the message box, or one ACE-Step made, has none. To restyle those, ask for a restyle instead; it goes to an ACE-Step model (see the `music` page).
- A cover can't also borrow another song's sound.
- A model that doesn't report scores is never sent one.
