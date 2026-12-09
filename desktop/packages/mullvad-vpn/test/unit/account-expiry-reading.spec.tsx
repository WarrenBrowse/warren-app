import { renderToStaticMarkup } from 'react-dom/server';
import { ServerStyleSheet } from 'styled-components';
import { describe, expect, it, vi } from 'vitest';

// The renderer component library reads `window.env.platform` at top level.
vi.hoisted(() => {
  (globalThis as { window?: unknown }).window = {
    env: { platform: 'linux', development: false },
  };
});

import { FormattedAccountExpiry } from '../../src/renderer/components/views/account/components/formatted-account-expiry/FormattedAccountExpiry';
import { PaidUntilField } from '../../src/renderer/components/views/account/components/paid-until-field/PaidUntilField';

const neverActivated = new Date(0).toISOString();

function render(element: React.ReactElement): string {
  const sheet = new ServerStyleSheet();
  try {
    return renderToStaticMarkup(sheet.collectStyles(element));
  } finally {
    sheet.seal();
  }
}

// The account view of a wallet whose beta grant is still on its way read the
// 404 as "OUT OF TIME", in red, while the out-of-time route held it back.
describe('the paid-until reading of the account view', () => {
  it('says the beta access is being activated while the grant of a new wallet is pending', () => {
    const html = render(
      <FormattedAccountExpiry expiry={neverActivated} locale="en" betaGrantPending />,
    );

    expect(html).toContain('Activating your beta access');
    expect(html).not.toContain('OUT OF TIME');
  });

  it('reads out of time once the grant has ended without access', () => {
    const html = render(
      <FormattedAccountExpiry expiry={neverActivated} locale="en" betaGrantPending={false} />,
    );

    expect(html).toContain('OUT OF TIME');
  });

  it('never hides a lapsed access behind the pending grant', () => {
    const html = render(
      <FormattedAccountExpiry expiry="2020-01-01T00:00:00.000Z" locale="en" betaGrantPending />,
    );

    expect(html).toContain('OUT OF TIME');
  });
});

// Nothing is paid for while the beta grant of a new wallet is on its way, so
// a "Paid until" label over the activation line read as a paid date.
describe('the paid-until field of the account view', () => {
  it('drops its label while the grant of a new wallet is pending, and takes it back when it ends', () => {
    const pending = render(<PaidUntilField expiry={neverActivated} locale="en" betaGrantPending />);

    expect(pending).toContain('Activating your beta access');
    expect(pending).not.toContain('Paid until');

    const ended = render(
      <PaidUntilField expiry={neverActivated} locale="en" betaGrantPending={false} />,
    );

    expect(ended).toContain('Paid until');
    expect(ended).toContain('OUT OF TIME');
  });
});
