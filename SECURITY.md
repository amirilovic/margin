# Security policy

Report a vulnerability through GitHub's private vulnerability reporting. Open the repository's Security tab, choose "Report a vulnerability", and describe what you found, how to reproduce it, and the version or commit you tested.

Do not open a public issue or pull request for a vulnerability.

Margin is early and has no released versions yet, so fixes go to `main`. You will get a reply on the report. When the fix is merged, the report is published as an advisory.

Margin runs the coding agent you pick, and that agent can read and edit the files you open. Anything you can make an agent do by writing a prompt is not a vulnerability in Margin. A way to make Margin do something the user did not allow, such as reading files outside the open file's permissions or running code from an extension that did not declare it, is.
