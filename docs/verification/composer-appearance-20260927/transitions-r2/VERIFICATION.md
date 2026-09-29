# Atomic appearance transition regression — r2

The installed WKWebView check exposed stale control colors and shadows immediately after changing appearance. These targeted browser runs supplement the original complete appearance suite without replacing it.

| Run | Wide journeys | Palette changes | Page errors | Result |
| --- | ---: | ---: | ---: | --- |
| Before-fix WebKit control | 1 attempted | 1 | 0 | Expected failure |
| Fixed Chromium | 1 | 11 | 0 | Pass |
| Fixed WebKit | 1 | 11 | 0 | Pass |

All journeys use 1400 × 900. The existing full suite covers 900 × 640 separately.

Seven explicit/System changes sample the project, working-copy, model and options labels and composer shadow synchronously in the appearance-change event, in a microtask, in each of the first two animation frames, and after 220 ms. Four additional changes occur rapidly in a single task. Every fixed-run sample matches the resolved palette tokens, and sampled label contrast stays at least 4.5:1. Normal control transitions resume, the exact composer instance and unsent draft remain present, and no coding turn is sent.

The before-fix control confirms the regression catches the reported defect: the project label remained at the old light color `rgb(102, 102, 110)` in the first Dark event, microtask and frame, with 2.80:1 contrast. The shadow also retained the previous palette. The fixed engines pass these same assertions immediately.

Reports are preserved verbatim with original temporary screenshot paths; images with matching basenames are stored beside each report.

- [Fixed Chromium report](chromium/report.json), [log](chromium/run.log), [final Light screenshot](chromium/appearance-transition-light-1400.png)
- [Fixed WebKit report](webkit/report.json), [log](webkit/run.log), [final Light screenshot](webkit/appearance-transition-light-1400.png)
- [Before-fix expected failure](before-fix-webkit/report.json)

This is isolated assembled-React fixture evidence using synthetic native responses. Installed WKWebView verification remains a separate release check.
