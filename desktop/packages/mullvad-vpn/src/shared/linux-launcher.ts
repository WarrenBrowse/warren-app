import { ProductEnvironment, productEnvironment } from './constants/product-env';

// `warren-exclude` runs a program outside the tunnel, `warren-include` runs it
// as one of the only programs inside it (include-only mode).
export type LinuxLauncher = 'warren-exclude' | 'warren-include';

// The command a package installs a launcher as: each environment but
// production adds its suffix, so a beta and a production install coexist
// (`envSuffix` in tasks/distribution.cjs). What the app runs and what it tells
// the user to run are both this name.
export function linuxLauncherName(
  launcher: LinuxLauncher,
  env: ProductEnvironment = productEnvironment,
): string {
  return env === 'prod' ? launcher : `${launcher}-${env}`;
}
