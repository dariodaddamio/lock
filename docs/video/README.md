# The film on the Overview page

| File | What it is |
| --- | --- |
| `record.py` | Runs the real `lock` in a throwaway repository and writes what it prints to `recorded.json` |
| `recorded.json` | The recorded output. The film shows no terminal text that is not in it. |
| `script.mjs` | The captions, and which recorded lines appear when |
| `film.html` | Draws one moment of the film, with the fonts and colours of the site |
| `build.mjs` | Takes the pictures and writes `public/lock-demo.mp4` and `public/lock-demo.webp` |

To make it again after a release, run these in `docs/`. You need Python on macOS or Linux, Playwright and ffmpeg.

```sh
python3 video/record.py ../target/release/lock
node video/build.mjs
```

The agent's side is the message that Claude Code sends to its hooks, sent by the script. No agent runs. The text in the film's description on the Overview page has to fit the film, so check it too.
