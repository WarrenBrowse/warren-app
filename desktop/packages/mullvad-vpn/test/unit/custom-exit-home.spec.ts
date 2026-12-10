import { describe, expect, it } from 'vitest';

import { sceneryTargetCountry } from '../../src/renderer/components/CountryBackdrop/scenery';
import { locationRowLabel } from '../../src/renderer/components/views/main/home/location-name';
import { TunnelState } from '../../src/shared/daemon-rpc-types';

// The daemon reports a custom exit with no country or city, named by the label
// its owner typed in the form, which promises that name while connected.
const customExit = { country: '', city: undefined, hostname: 'Home exit', code: undefined };
const helsinki = { country: 'Finland', city: 'Helsinki', hostname: 'fi-hel-bveh1', code: 'fi' };
const pickedFrance = { name: 'France', code: 'fr' };

const tunnelTo = (state: 'connecting' | 'connected', country: string) =>
  ({ state, details: { location: { country } } }) as unknown as TunnelState;

describe('locationRowLabel, what the row under the controls names', () => {
  it('names the location picked in the list while no tunnel is up', () => {
    expect(locationRowLabel(undefined, pickedFrance)).toEqual(pickedFrance);
  });

  it('names a listed exit by its place, with its flag', () => {
    expect(locationRowLabel(helsinki, pickedFrance)).toEqual({
      name: 'Finland, Helsinki',
      code: 'fi',
    });
  });

  it('names a custom exit the way the daemon does, without the flag of a list pick', () => {
    expect(locationRowLabel(customExit, pickedFrance)).toEqual({ name: 'Home exit' });
  });
});

describe('sceneryTargetCountry, the art behind a tunnel', () => {
  it('shows the country picked in the list until the daemon reports the exit', () => {
    const connecting = { state: 'connecting' } as TunnelState;
    expect(sceneryTargetCountry(connecting, 'France')).toBe('France');
  });

  it('shows the exit country the daemon reports', () => {
    expect(sceneryTargetCountry(tunnelTo('connecting', 'Finland'), 'France')).toBe('Finland');
    expect(sceneryTargetCountry(tunnelTo('connected', 'Finland'), 'France')).toBe('Finland');
  });

  it('shows no country of the list for a custom exit, which has none', () => {
    expect(sceneryTargetCountry(tunnelTo('connecting', ''), 'France')).toBeUndefined();
    expect(sceneryTargetCountry(tunnelTo('connected', ''), 'France')).toBeUndefined();
  });
});
