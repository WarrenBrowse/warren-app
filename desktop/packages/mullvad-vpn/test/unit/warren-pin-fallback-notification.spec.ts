import * as grpcTypes from 'management-interface/management-interface/grpc-types';
import { describe, expect, it } from 'vitest';

import { convertFromWarrenStatus } from '../../src/main/grpc-type-convertions';
import { WarrenPinFallbackNotificationProvider } from '../../src/renderer/lib/notifications';
import { TunnelState } from '../../src/shared/daemon-rpc-types';

const connected = { state: 'connected' } as TunnelState;
const connecting = { state: 'connecting' } as TunnelState;
const disconnected = { state: 'disconnected' } as TunnelState;

describe('Warren pinned location fallback banner', () => {
  it('stays hidden while the circuit is on the chosen location', () => {
    const provider = new WarrenPinFallbackNotificationProvider({
      pinFallbackActive: false,
      tunnelState: connected,
    });
    expect(provider.mayDisplay()).to.be.false;
  });

  it('says the chosen location is under maintenance while the connection runs elsewhere', () => {
    const provider = new WarrenPinFallbackNotificationProvider({
      pinFallbackActive: true,
      tunnelState: connected,
    });
    expect(provider.mayDisplay()).to.be.true;

    const notification = provider.getInAppNotification();
    expect(notification.indicator).to.equal('warning');
    expect(notification.subtitle).to.contain('You are connected through another location');
    expect(notification.action).to.be.undefined;
  });

  it('says nothing while no connection runs, since its text says one does', () => {
    for (const tunnelState of [connecting, disconnected]) {
      const provider = new WarrenPinFallbackNotificationProvider({
        pinFallbackActive: true,
        tunnelState,
      });
      expect(provider.mayDisplay()).to.be.false;
    }
  });

  it('reads the flag the daemon pushes in its status', () => {
    const status = new grpcTypes.WarrenStatus();
    expect(convertFromWarrenStatus(status).pinFallbackActive).to.be.false;

    status.setPinFallbackActive(true);
    const decoded = grpcTypes.WarrenStatus.deserializeBinary(status.serializeBinary());

    expect(convertFromWarrenStatus(decoded).pinFallbackActive).to.be.true;
  });
});
