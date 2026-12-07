# Sounds

All sources are CC0 (public domain) from Freesound; the originals are kept
here so the clips can be recut.

- `putt.mp3`, `cup.mp3`: from "Minigolf putt, right into the hole!" by
  pfranzen, https://freesound.org/people/pfranzen/sounds/512505/
  (`source-putt-hole.ogg`).
- `wall.mp3`: one bounce from "Bouncy Ball Bouncing on Concrete -3" by
  NathanaelBray, https://freesound.org/people/NathanaelBray/sounds/650978/
  (`source-concrete.wav`), pitched up 30% to sound like a harder ball.

Remake them with (`-ss` goes before `-i`, so fade times count from the
start of the clip):

    ffmpeg -ss 0.080 -t 0.42 -i source-putt-hole.ogg -ac 1 -ar 44100 \
      -af "asetpts=PTS-STARTPTS,volume=-2dB,afade=t=in:d=0.004,afade=t=out:st=0.22:d=0.20" \
      -c:a libmp3lame -b:a 96k putt.mp3
    ffmpeg -ss 0.895 -t 1.45 -i source-putt-hole.ogg -ac 1 -ar 44100 \
      -af "asetpts=PTS-STARTPTS,volume=-2dB,afade=t=in:d=0.004,afade=t=out:st=1.10:d=0.35" \
      -c:a libmp3lame -b:a 96k cup.mp3
    ffmpeg -ss 0.700 -t 0.15 -i source-concrete.wav -ac 1 \
      -af "asetpts=PTS-STARTPTS,asetrate=44100*1.3,aresample=44100,afade=t=in:d=0.003,afade=t=out:st=0.045:d=0.065" \
      -c:a libmp3lame -b:a 96k wall.mp3

web/index.html falls back to synthesized sounds if these fail to load.
