# Voice recognition (experimental)

Turn on **Meetings** first. Then enable **Labs → Voice recognition** to recognise recurring voices on the
remote track of recorded meetings and imported audio. Hex uses the same
on-demand CAM++ model as speaker diarization. The switch leaves your existing
diarization and call-app naming preferences unchanged.

By default, Hex uses speaker embeddings only in memory within a single
meeting. This Lab is an explicit exception. It keeps selected fingerprints
encrypted on this device so a speaker can be recognised in later meetings.
The recognition feature does not upload audio or fingerprints. The model
may be downloaded. Confirmed remote names and time ranges are transcript
data outside the encrypted library. They survive forgetting a voice.

Enable this only for recordings you have permission to process this way.
Opening Meetings starts indexing past recordings with available audio, newest
first. Unreadable tracks are deferred for a minute so other recordings can proceed. Newly finished recordings are also processed in the background. Leave
Meetings open to catch up after a model download. Under **Search voices**,
Hex shows the current track, recording time and queue, then the number of
samples awaiting review. Transcripts alone cannot
supply fingerprints. By default, Hex fingerprints only system audio.

## Include microphone speech

With the Lab enabled, turn on **Meetings → Settings → Recognise voices on the microphone**.
This uses the microphone track Hex already records, including saved audio from
meetings previously scanned for remote voices. Keep Meetings open while the
library catches up. It does not start a recording or change audio retention.
Any speaker near that microphone can contribute samples. Overlapping system
speech and low-quality windows are excluded. The Recordings pane shows a coloured speaker key above
indexed transcripts. Select a name to review samples in Voices. A question
mark indicates an unconfirmed match. With microphone recognition enabled,
**Unassigned · Microphone** means Hex could not match the line to one voice.
Microphone labels here are for review only.
Exports keep the original microphone attribution. Turning the option off stops new microphone fingerprinting.
Previously collected samples remain until forgotten or the library is deleted.

## Review a voice

**Search voices** finds names and nicknames across the whole library. With
more than 24 voices, use **Previous** and **Next** to browse pages, or choose
**Needs review** to limit the list to people with unconfirmed samples.
The filter counts people. The status above it counts samples. Choose **All**
to clear the filter.

**Merge** and **Reassign** have a separate search field for larger lists.
You can search without leaving the current voice. Each page shows up to six
choices. When reassigning a sample, Hex puts a suggested match first if one
is available.

1. Open **Meetings → Voices**. Select a nickname to see its meeting samples.
2. Choose **… → Rename…** on the profile and enter up to 64 characters.
   Press Enter or click the pencil to save. **… → Delete…** asks for
   confirmation before removing the voice and its samples.
   Use the palette icon to pick a colour or enter a Hex or RGB value.
   Hex adjusts the text for contrast when needed. **Automatic** restores the
   original colour. New voices get a hue as far as possible from their nearest
   neighbour, including custom colours. The name breaks ties. Renaming leaves
   existing colours unchanged.
3. Play a sample and select **✓** to confirm the speaker. The sample moves
   to **History** below the review queue. Expand it to replay or correct a
   sample. The dots behind the controls follow the audio during playback.
   Choose **… → Reassign…** to listen to other voices and move one sample. **Move back** restores its
   previous assignment. When a move empties a voice, Hex selects the
   destination and expands History. Choose **… → Delete fingerprint…** to
   remove one fingerprint and its saved clip after confirmation. Deleting
   the last sample removes that profile. The meeting recording stays intact.
4. Under **… → Merge**, use Play beside a possible match to hear an available
   sample before choosing **Merge**. Hex prefers confirmed examples. In the
   destination profile, **… → Merge → Unmerge** restores samples still in that
   merge and leaves later moves alone. For nested merges, undo the latest
   merge first. Only moves and merges made with this version or later have
   history. History is stored in the encrypted library and contains no extra
   audio. Undo cannot recover expired or deleted clips.
5. Search Meetings for a nickname to find labelled turns.

Each confirmation adds a reference fingerprint to that voice. Hex rechecks
unconfirmed samples against the confirmed examples. Future clear segments
can match a voice when the best example scores high enough and clearly beats
the next voice. The count shows how many examples you have confirmed.
There is no fixed count that guarantees accuracy or finishes training.

Hex uses clear segments of 1.5 to 4 seconds for automatic matching. On the
microphone track, it also groups additional excerpts of 0.8 to 5 seconds
within each meeting for review. These groups can split a speaker or combine
different speakers. Only confirmed examples from this extra pass can guide
matching in other meetings. Hex checks previously indexed microphone recordings
once for missed speech while their audio is available.

Indexed transcripts keep each original line separate so adjacent speakers on
one microphone can have different labels. A long line may cover several
samples. If the samples disagree, Hex keeps the original line label.

## Profile quality

The percentage estimates how much evidence supports a profile. It cannot
predict the chance of correctly identifying someone. Confirmed audio counts
the duration of fingerprint windows, including any brief pauses. Overlapping
time within one meeting counts once, even across tracks. **Details** separates
pending time from confirmed time and shows the duration of saved clips.
Saved clips can include confirmed and unconfirmed samples.

The score gives up to 35 points for confirmed time, 20 for distinct meetings,
30 for consistency and 15 for separation from the closest confirmed voice.
If no other voice has confirmed samples, Hex scales the available 85 points
to 100. New profiles start at zero. The following are experimental minimums.

| Stage | Confirmed time | Meetings |
| --- | ---: | ---: |
| Learning | First sample | 1 |
| Developing | 15 seconds | 2 |
| Good | 30 seconds | 3 |
| Strong | 1 minute | 5 |
| Established | 3 minutes | 10 |

Hex compares each confirmed fingerprint with the average of the others,
giving longer samples more weight up to 2.5 seconds. With at least three
samples, unusual matches appear first in History. Review them before making
corrections. Inconsistent samples or another similar profile can limit the
stage. These checks run locally on the existing library. They do not collect
new audio, track prediction outcomes or change automatic assignments.

## Storage and deletion

Voiceprints, timestamps, suggestions and optional clips live in
`voices-v1.enc` in the Hex support directory. The key is held in the system
credential store. On Linux this requires an unlocked Secret Service. There
is no plaintext biometric fallback. If the key is lost, the library cannot
be restored from its file alone.

Hex reads both previous experimental library formats. The next save writes
fingerprints as lossless 32-bit floats and clips as 16-bit PCM inside the
encrypted file. Older builds cannot read the upgraded library. A save still rewrites the whole file. Confirmations, moves,
deletions, renames and colour changes can share a write when queued together.

**Meetings → Settings → Keep voice clips** is off by default. Playback uses the recording while available.
Opting into clips saves up to three excerpts per voice separately from meeting
audio. These can outlive deletion of the recording. Turn clip retention off
to erase the saved excerpts. Deleting a meeting does not forget a voice.

**Forget voice** removes that voice's samples. Switch the Lab off and choose
**Delete voice library** in Meetings to erase the encrypted library.
You can also delete the library from the setup screen when Meetings is off.
Wait for **Voice library deleted**. If deletion fails, choose **Deletion failed. Retry**
and confirm again. Turning off Meetings or the Lab cancels pending indexing.
Re-enabling the Lab after deletion can rediscover voices from retained audio.

User-confirmed labels are transcript data. They are stored as names and time
ranges in `confirmed-speakers.json` beside the transcript, without vectors,
clips or voice IDs. Hex changes the speaker of a transcript entry only when one
confirmed name covers the entire entry without gaps or conflicting names.
The labels remain after disabling the Lab. Previously exported
Markdown files are unchanged. Automatic nicknames are displayed while the
desktop library is loaded. Separate CLI processes can read confirmed labels.

## Experimental limits

Before confirmation, one clear sample per voice can suggest the same nickname
in other meetings. Short review-only samples cannot do this. Once a voice has
confirmed samples, only those samples are used for cross-meeting matching.

Similarity scores are heuristics. A different headset, background noise or
similar voices may cause mistakes. Confirmations supply examples and can
reassign very similar provisional samples across meetings. They never retrain
CAM++ or override another confirmation. Do not use a match for authentication.
