/** Old addresses of this site. The pages of `old-addresses.json` are checked against this list. */
export const moved = {
  '/': {
    sections: {
      'quick-start': '/get-started/',
      '1-install-the-command': '/get-started/#1-install-the-command',
      '2-add-the-hooks-to-your-repository': '/get-started/#2-add-the-hooks-to-a-repository',
      '3-restart-the-agent-and-trust-the-hooks': '/get-started/#3-let-the-agent-run-the-hooks',
      '4-lock-something': '/get-started/#4-lock-one-line',
      '5-check-the-setup': '/get-started/#5-try-to-break-it',
      'what-happens-next': '/using/#approve-an-agents-change',
      next: '/get-started/',
    },
  },
  '/commands/': {
    sections: {
      'check-for-unapproved-changes': '/commands/#check-for-changes-without-approval',
      update: '/commands/#update-and-remove',
      'used-by-the-agents': '/commands/#other-commands',
    },
  },
  '/how-it-works/': {
    sections: {
      'many-agents-in-one-repository': '/how-it-works/#time-limits',
      'speed-and-size': '/how-it-works/#what-it-costs',
    },
  },
  '/limits/': {
    sections: {
      'changes-that-the-commit-check-catches': '/limits/#caught-at-the-commit',
      'changes-that-only-ci-or-a-review-catches': '/limits/#caught-only-in-ci-or-in-review',
      'tools-that-conflict-with-lock': '/limits/#tools-that-get-in-the-way',
      'why-not-only-a-rule-in-agentsmd': '/#why-not-only-a-rule',
    },
  },
  '/team/': {
    sections: {
      '3-require-a-review-of-each-approval': '/team/#3-review-each-approval',
      'on-a-pull-request': '/team/#when-the-check-fails',
    },
  },
  '/markers/': {
    to: '/using/#lock-text',
    sections: {
      'file-types': '/using/#file-types',
      'when-a-marker-is-broken': '/using/#when-a-marker-is-broken',
    },
  },
  '/faq/': {
    to: '/limits/#when-a-change-got-through',
    sections: {
      'can-i-add-another-agent': '/limits/#tools-that-get-in-the-way',
      'how-do-i-change-locked-text-myself': '/using/#commit-the-change-with-its-approval',
      'how-do-i-remove-lock': '/commands/#update-and-remove',
      'how-do-i-update-lock': '/commands/#update-and-remove',
      'what-happens-when-locked-text-is-moved-or-renamed': '/using/#move-or-rename-locked-text',
      'what-if-the-agent-commits-my-edit': '/using/#commit-the-change-with-its-approval',
      'why-is-the-commit-still-refused-after-i-approved-the-change': '/limits/#when-a-commit-is-still-refused',
    },
  },
};
