Upgrade json5 to 1.x (with a pre-parse nesting-depth guard for untrusted VST3 `moduleinfo.json`) and symphonia to 0.6.
Decoded output matches symphonia 0.5 frame counts and untrimmed encoder padding (including discarding Ogg Vorbis packet 0 priming output), with only sub-LSB float rounding differences in AAC/Vorbis IMDCT remaining.
