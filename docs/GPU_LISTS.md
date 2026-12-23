# GPU list nodes

A node of the frame's ordering list may carry at most 16 words after its tag.
The GPU's command FIFO holds 16 words, and on a console the list walk does not
wait for room inside a node, so a longer node loses words when the GPU is busy
(a long VRAM copy, a large primitive). On the first console run of the demo disc
the title's PRESS START, one 41-word node of sprites, drew only its last two
letters ("RT"), and the frame's closing GP0(1Fh) never ran, so the title froze.
The emulator delivers such a node whole, so only a guard notices.

* Text goes in nodes of three glyphs (the font's page and three sprites, 13 words).
* A trail span and a nozzle flare are two nodes, the menu bar a node a quad,
  the glint a node a quad.
* `wo-tools test` sets `PSOXIDE_CHECK_GPU_LL_FIFO=1`, which stops the emulator at
  any node over 16 words. Keep new packets within it: `Frame::packet` and
  `Frame::packet_at` take at most 16 words.
