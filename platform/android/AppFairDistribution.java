// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later
package dev.daybrite.day.bridge;

import android.content.Context;
import android.content.pm.InstallSourceInfo;
import android.content.pm.PackageManager;
import android.os.Build;

public final class AppFairDistribution {
    private static final String PLAY = "com.android.vending";
    private static final int UNKNOWN = 0, GOOGLE_PLAY = 1, OUTSIDE_PLAY = 2;

    private AppFairDistribution() {}

    @SuppressWarnings("deprecation")
    public static int installChannel() {
        Context context = DayRuntime.ctx;
        if (context == null) return UNKNOWN;
        PackageManager packages = context.getPackageManager();
        String name = context.getPackageName();
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                InstallSourceInfo source = packages.getInstallSourceInfo(name);
                if (PLAY.equals(source.getInitiatingPackageName())) return GOOGLE_PLAY;
                return classifyInstaller(source.getInstallingPackageName());
            }
            return classifyInstaller(packages.getInstallerPackageName(name));
        } catch (PackageManager.NameNotFoundException | RuntimeException unavailable) {
            return UNKNOWN;
        }
    }

    // A successful lookup with a null installer is normal for adb sideloads.
    private static int classifyInstaller(String installer) {
        return PLAY.equals(installer) ? GOOGLE_PLAY : OUTSIDE_PLAY;
    }
}
