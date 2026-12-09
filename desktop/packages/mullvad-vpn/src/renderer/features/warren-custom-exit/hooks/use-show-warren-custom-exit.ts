import { useSelector } from '../../../redux/store';

// Gate for the advanced custom-exit setting. Dev builds show it always, so
// the escape hatch stays out of the shipped UI for everyone who never set
// one. A custom exit that is on (set through the gRPC interface or
// `settings.json` on a release build) shows it too: the tunnel then runs
// through it, and the form is where it can be read and turned off.
export function useShowWarrenCustomExit() {
  const enabled = useSelector((state) => state.settings.warrenCustomExit.enabled);
  return window.env.development || enabled;
}
