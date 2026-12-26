# Three versions of the post

For X and LinkedIn. The facts are in [REPORT.md](REPORT.md).

## 1. Many agents

> Lock keeps coding agents from changing text you marked as final, until you approve the exact change.
>
> With 8 scripted agents at once in a repository of 10,000 files, version 0.3.6 blocked 54 of 120 shell commands. Version 0.4.0 blocked none.
>
> lock.dariodaddamio.com

42 words, 266 characters as X counts them. **Carried by:** 54 of 120 calls blocked in 0.3.6 and 0 of 120 in 0.4.0, on one Linux machine. The agents were scripts that worked without a pause.

## 2. Large repository

> Lock stops a coding agent from rewriting the lines you settled, such as prices or released notes.
>
> With 10,000 files, its check before a shell command takes 80 percent less time in 0.4.0 than in 0.3.6. With 10 files it takes longer.
>
> lock.dariodaddamio.com

43 words, 257 characters as X counts them. **Carried by:** 1,071 ms in 0.3.6 and 214 ms in 0.4.0, median of 120 runs each on one Linux machine. The slower case is 10 files: 17 ms and 27 ms.

## 3. Cost of an edit

> Put two comment lines around your launch copy, and Lock refuses an agent's edit to it until you say yes.
>
> That check takes 2.7 ms on my Linux test machine, with 10 files or 10,000.
>
> lock.dariodaddamio.com

36 words, 205 characters as X counts them. **Carried by:** 2.7 ms, median of 120 runs in each of the three repository sizes, version 0.4.0. It says nothing about faster: 0.3.6 needed 2.6 ms.

## Which one to send

Send the first. Its first line says what Lock is for. Its number needs no knowledge of milliseconds: commands were blocked, and now they are not. It is also the problem that people ran into, and it holds without a "faster" that would need the slower cases next to it.

The second is true, but it has to admit a slower case to be fair, which takes the point away. The third suits a reader who asks what Lock costs, and it has no news in it.

All three fit into the 280 characters of X.
