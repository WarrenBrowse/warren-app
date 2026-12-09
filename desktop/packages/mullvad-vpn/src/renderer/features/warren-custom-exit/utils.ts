import { WarrenCustomExitSettings } from '../../../shared/daemon-rpc-types';

// The shape of a paste only: a version prefix and hexadecimal, whitespace
// ignored since a paste may wrap. The daemon reads it through the engine's
// reader, which names any other refusal, so a key of a new suite needs no
// change here.
export function exitStringIsValid(value: string): boolean {
  if (value === '') {
    return true;
  }
  return /^wgexit[0-9]+:[0-9a-fA-F]+$/.test(value.replace(/\s/g, ''));
}

// A pasted exit string replaces the separate keys of the frozen format, so
// clearing the string later never brings back keys from an older server.
export function withoutSeparateKeys(settings: WarrenCustomExitSettings): WarrenCustomExitSettings {
  return { ...settings, pubkeyHex: '', x25519MultihopPubkeyHex: '', exitIdHex: '' };
}
