#!/usr/bin/env bash
# Resolve the Android build's Gradle plugins on their own, with retries, so
# the release build starts on a warm cache.
#
#   ci/gradle-warm-plugins.sh [gradlew]    (from android/)
#
# Several plugins (ktfmt, play-publisher, rust-android) live on the Gradle
# Plugin Portal alone, and a cold hosted runner sometimes gets no answer for
# them: "Plugin [id: 'com.ncorti.ktfmt.gradle', ...] was not found in any of
# the following sources" stopped the first attempt of release runs 49457294790
# and 49689600751, both green on a rerun. A retry passes
# --refresh-dependencies because Gradle caches a miss.
set -uo pipefail

gradlew="${1:-./gradlew}"
attempts=3
pause="${WARREN_GRADLE_WARM_PAUSE:-30}"

for attempt in $(seq 1 "$attempts"); do
	args=(help --stacktrace)
	[ "$attempt" -gt 1 ] && args+=(--refresh-dependencies)
	if "$gradlew" "${args[@]}"; then
		exit 0
	fi
	if [ "$attempt" -lt "$attempts" ]; then
		echo "::warning title=Gradle plugins::resolution failed on attempt $attempt/$attempts; retrying in ${pause}s"
		sleep "$pause"
	fi
done
echo "::error title=Gradle plugins::still unresolved after $attempts attempts"
exit 1
