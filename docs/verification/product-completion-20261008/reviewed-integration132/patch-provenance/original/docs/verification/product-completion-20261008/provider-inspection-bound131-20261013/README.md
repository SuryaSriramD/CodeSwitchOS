# Provider fixture final-page observation

The warm helper retains exactly 1000 allowed original native pages. It now observes actual returned progress.complete after each allowed advance, including the final one, rather than unconditionally failing after the last call. Remaining failure reports only bounded progress counters. This does not establish that the native131 context failure occurred exactly on page 1000: a genuine cold proof larger than this bound remains open pending the focused native diagnostic. No census requirement, writer, deadline, or authority check changes.

Root-based artifact only. Original native131 failures remain preserved. Rustfmt and patch apply checks passed; native tests were not run in this specialist checkout.
