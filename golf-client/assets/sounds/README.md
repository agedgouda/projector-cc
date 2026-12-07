# Sounds

All sources are CC0 (public domain) from Freesound; the originals are kept
here so the clips can be recut.

- `putt.mp3`, `cup.mp3`: from "Minigolf putt, right into the hole!" by
  pfranzen, https://freesound.org/people/pfranzen/sounds/512505/
  (`source-putt-hole.ogg`).
- `wall.mp3`: one bounce from "Bouncy Ball Bouncing on Concrete -3" by
  NathanaelBray, https://freesound.org/people/NathanaelBray/sounds/650978/
  (`source-concrete.wav`), pitched up 30% to sound like a harder ball.
- `clap.mp3`: the first seconds of "people clap field recording" by
  Garuda1982, https://freesound.org/people/garuda1982/sounds/535321/
  (`source-clap.wav`), faded out. Plays as a round starts.
- `applause.mp3`: "Small Crowd Applause Loop" by Robo9418,
  https://freesound.org/people/robo9418/sounds/878720/ (`source-applause.wav`),
  played twice through and faded out. Plays with the score card for par or
  better.
- `aww.mp3`: "aww.wav" by phmiller42,
  https://freesound.org/people/phmiller42/sounds/124996/ (`source-aww.wav`),
  turned down and faded out. Plays with the score card for worse than par.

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
    ffmpeg -ss 0.7 -t 4.5 -i source-clap.wav -ac 1 -ar 44100 \
      -af "asetpts=PTS-STARTPTS,volume=3dB,afade=t=in:d=0.3,afade=t=out:st=2.7:d=1.8" \
      -c:a libmp3lame -b:a 80k clap.mp3
    ffmpeg -stream_loop 1 -i source-applause.wav -ac 1 -ar 44100 \
      -af "asetpts=PTS-STARTPTS,volume=5dB,afade=t=in:d=0.15,afade=t=out:st=3.0:d=1.69" \
      -t 4.69 -c:a libmp3lame -b:a 80k applause.mp3
    ffmpeg -i source-aww.wav -ac 1 -ar 44100 \
      -af "volume=-4dB,afade=t=in:d=0.02,afade=t=out:st=1.5:d=0.5" \
      -c:a libmp3lame -b:a 80k aww.mp3

web/index.html falls back to synthesized sounds if these fail to load.
