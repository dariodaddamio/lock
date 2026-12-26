// What the film shows and when. Every line of terminal text comes from recorded.json; only the captions are written here.
import { readFileSync } from 'node:fs';

const recorded = Object.fromEntries(JSON.parse(readFileSync(new URL('recorded.json', import.meta.url), 'utf8')).map((step) => [step.step, step]));
const rows = (text) => text.replace(/\n$/, '').split('\n');
const command = ({ command: text }, at) => ({ parts: [['$ ', 'soft'], [text, 'command']], at });

/** A line of the locked file with the colours of the site's code blocks. */
const code = (text) => {
  if (text.startsWith('/*')) return { parts: [[text, 'comment']] };
  const [, words, value, end] = text.match(/^(export const )tagline = (".*")(;)$/);
  return { parts: [[words, 'keyword'], ['tagline = '], [value, 'added'], [end]] };
};
/** Red and green, where the output marks a line as removed or added. */
const change = (text) => (/^\s*-(?!-)/.test(text) ? 'removed' : /^\s*\+(?!\+)/.test(text) ? 'added' : '');
/** Breaks a line between words. Only the message to the agent has one that is too long for the picture. */
const wrap = (text) => text.replace(/(.{1,86})(?: |$)/g, '$1\n').trimEnd().split('\n');

const { tool_input: edit } = recorded.refused.input;
const refusal = rows(JSON.parse(recorded.refused.output).hookSpecificOutput.permissionDecisionReason);
const answer = rows(recorded.approve.output.replace(/\x1b\[[0-9;]*m/g, ''));
const question = answer.findIndex((line) => line.startsWith('> '));

export const scenes = [
  {
    caption: 'This line is locked',
    seconds: 3.6,
    size: 44,
    lines: [command(recorded.file), ...rows(recorded.file.output).map(code)],
  },
  {
    caption: 'An agent tries to change it, and Lock refuses',
    seconds: 7.8,
    lines: [
      { parts: [[`"tool_name": ${JSON.stringify(recorded.refused.input.tool_name)}`]] },
      { parts: [[`"old_string": ${JSON.stringify(edit.old_string)}`]] },
      { parts: [[`"new_string": ${JSON.stringify(edit.new_string)}`]] },
      { at: 1.8 },
      ...refusal.flatMap((text, index) =>
        wrap(text).map((line) => ({ text: line, at: 1.8, kind: index === 0 ? 'command' : change(line) || (index > 8 ? 'soft' : '') }))),
    ],
  },
  {
    caption: 'You see the exact change and answer',
    seconds: 10,
    scroll: { at: 6.6, lines: answer.length - question - 1 },
    lines: [
      command(recorded.approve),
      ...answer.slice(0, question).map((text) => ({ text, at: 0.8, kind: change(text) || (/^ {4,5}\/\*/.test(text) ? 'comment' : '') })),
      { text: '> ', at: 0.8, typed: { text: recorded.approve.typed, at: 6 } },
      ...answer.slice(question + 1).map((text) => ({ text, at: 6.6 })),
    ],
  },
  {
    caption: 'The same edit goes through, and only that change',
    seconds: 6,
    size: 36,
    lines: [
      command(recorded.diff),
      ...rows(recorded.diff.output).map((text) => ({ text, at: 0.8, kind: change(text) || (/^( |@@)/.test(text) ? '' : 'soft') })),
      { at: 2.6 },
      command(recorded.check, 2.6),
      ...rows(recorded.check.output).map((text) => ({ text, at: 2.6 })),
    ],
  },
];

/** The second of the film that serves as the still picture. */
export const still = 16.8;
