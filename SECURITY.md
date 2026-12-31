# Security

codescope reads source code and prints text. It makes no network calls, needs no credentials and
collects nothing. It never runs the code it reads, nor any build script.

What it does to your machine:

- `install` and `uninstall` change the settings files of the agent you name, in the current project.
- The hook keeps a small file for each session in the system's temporary folder: the problems it has
  already mentioned, so that it does not repeat them.
- It runs `git` to find out what changed.
- For Java it reads class files from the JDK and from the jars your build has already downloaded. It does
  not open `gradle.properties` or `settings.xml`.

A crafted source file that makes it crash, hang or use memory without limit is a bug we want to hear about.

## Reporting

Please do not open a public issue. Write to **abdulmunimjemal@gmail.com** with the steps to
reproduce it and the output of `codescope --version`. You will get an answer within a few days.

The latest release gets fixes.
