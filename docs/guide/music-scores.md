---
title: Covers and retakes with ACE Music
description: Making a song that follows an ABC score, from a file or a song ACE Music made, and retaking an ACE Music song: keeping its start and writing the rest again.
---

# Covers and retakes with ACE Music

A cover keeps a song's tune and chords and changes everything else: the style, the instruments and the voice. It follows a score in ABC notation. Only a music model that takes a score can make one; today that is ACE Music on llama-toolchest. Its row in Settings → Music generation says "covers from a score".

## Restyle a song ACE Music made

ACE Music writes a score for every song before it makes the audio, and Haruspex keeps that score with the song. Ask for a cover of it:

- "Make that last song a smoky jazz trio."
- "The same tune as a lullaby, on piano."

The cover is as long as the original unless you ask for another length. Give the lyrics again to keep the words, or new ones to change them.

## Follow your own score

Put an `.abc` file in the working folder and name it: "a cover of melody.abc as a folk song with fiddle". Give a length, or the default from Settings → Music generation is used.

## Keep the start and write the rest again

A retake keeps the first part of a song ACE Music made and writes everything after it again: "keep the first 30 seconds of that song and redo the rest". The caption, lyrics, length, tempo and key stay the same. Each retake has a new seed, so ask again for another take.

A retake starts from the song's job on the llama-toolchest server, not from a file. So it works only:

- within a day of making the song. llama-toolchest deletes a job after 24 hours.
- while the model that made it is still in Settings → Music generation and switched on.

To let retakes work, Haruspex leaves each ACE Music job on the server for that day, instead of deleting it once the song is downloaded. llama-toolchest keeps the song's raw audio for that time: about 140 MB for a 3-minute song.

## Limits

- The score, the lyrics and the caption together must fit in what the model reads: 64,000 bytes for ACE Music. A score of a 10-minute song is well under that.
- Only songs an ACE Music model made in Haruspex have a score. A song you drop on the message box, or one ACE-Step made, has none. To restyle those, ask for a restyle instead; it goes to an ACE-Step model (see the `music` page).
- A cover can't also borrow another song's sound.
- A model that doesn't report scores is never sent one.
- A song you drop on the message box can't be retaken. To change part of one, ask to redo that stretch (see the `music` page).
