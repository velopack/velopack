import {writeFileSync} from "fs";
import path from "path";
import {VelopackApp, VelopackLocatorConfig} from "../src";
import {isWindows, tempd3, updateExe} from "./helper";

// An installed app in temporary folders. Its store says that the update binary has just cleaned up, so the start of
// the app does not run it in the background.
function tempLocator(storeDir: string, rootDir: string): VelopackLocatorConfig {
  writeFileSync(path.join(storeDir, "sweep.stamp"), "");
  return {
    ManifestPath: "../../test/fixtures/Test.Squirrel-App.nuspec",
    PackagesDir: storeDir,
    RootAppDir: rootDir,
    UpdateExePath: updateExe(),
    CurrentBinaryDir: path.join(rootDir, "current"),
    IsPortable: true,
  };
}

class HookTester {
  public afterInstall = false;
  public beforeUninstall = false;
  public beforeUpdate = false;
  public afterUpdate = false;
  public restarted = false;
  public firstRun = false;
  public version = "";

  static build(): [VelopackApp, HookTester] {
    let tester = new HookTester();
    let builder = VelopackApp.build();
    builder.onAfterInstallFastCallback((ver) => {
      tester.afterInstall = true;
      tester.version = ver;
    });
    builder.onBeforeUninstallFastCallback((ver) => {
      tester.beforeUninstall = true;
      tester.version = ver;
    });
    builder.onBeforeUpdateFastCallback((ver) => {
      tester.beforeUpdate = true;
      tester.version = ver;
    });
    builder.onAfterUpdateFastCallback((ver) => {
      tester.afterUpdate = true;
      tester.version = ver;
    });
    builder.onRestarted((ver) => {
      tester.restarted = true;
      tester.version = ver;
    });
    builder.onFirstRun((ver) => {
      tester.firstRun = true;
      tester.version = ver;
    });
    return [builder, tester];
  }
}

test("VelopackApp should handle restarted event", async () => {
  await tempd3(async (storeDir, rootDir, _) => {
    let [builder, tester] = HookTester.build();
    builder.setLocator(tempLocator(storeDir, rootDir)).run();

    expect(tester.afterInstall).toBe(false);
    expect(tester.beforeUninstall).toBe(false);
    expect(tester.beforeUpdate).toBe(false);
    expect(tester.afterUpdate).toBe(false);
    expect(tester.restarted).toBe(true);
    expect(tester.firstRun).toBe(false);
    expect(tester.version).toBe("1.0.0");
  });
});

test("VelopackApp should handle after-install hook", async () => {
  if (!isWindows()) return;
  let [builder, tester] = HookTester.build();
  builder.setArgs(["--veloapp-install", "1.2.3-test.4"]).run();

  expect(tester.afterInstall).toBe(true);
  expect(tester.beforeUninstall).toBe(false);
  expect(tester.beforeUpdate).toBe(false);
  expect(tester.afterUpdate).toBe(false);
  expect(tester.restarted).toBe(false);
  expect(tester.firstRun).toBe(false);
  expect(tester.version).toBe("1.2.3-test.4");
});

test("VelopackApp should handle before-uninstall hook", async () => {
  if (!isWindows()) return;
  let [builder, tester] = HookTester.build();
  builder.setArgs(["--veloapp-uninstall", "1.2.3-test"]).run();

  expect(tester.afterInstall).toBe(false);
  expect(tester.beforeUninstall).toBe(true);
  expect(tester.beforeUpdate).toBe(false);
  expect(tester.afterUpdate).toBe(false);
  expect(tester.restarted).toBe(false);
  expect(tester.firstRun).toBe(false);
  expect(tester.version).toBe("1.2.3-test");
});

test("VelopackApp should handle after-update hook", async () => {
  if (!isWindows()) return;
  let [builder, tester] = HookTester.build();
  builder.setArgs(["--veloapp-updated", "1.2.3"]).run();

  expect(tester.afterInstall).toBe(false);
  expect(tester.beforeUninstall).toBe(false);
  expect(tester.beforeUpdate).toBe(false);
  expect(tester.afterUpdate).toBe(true);
  expect(tester.restarted).toBe(false);
  expect(tester.firstRun).toBe(false);
  expect(tester.version).toBe("1.2.3");
});

test("VelopackApp should handle before-update hook", async () => {
  if (!isWindows()) return;
  let [builder, tester] = HookTester.build();
  builder.setArgs(["--veloapp-obsolete", "1.2.3-test.4"]).run();

  expect(tester.afterInstall).toBe(false);
  expect(tester.beforeUninstall).toBe(false);
  expect(tester.beforeUpdate).toBe(true);
  expect(tester.afterUpdate).toBe(false);
  expect(tester.restarted).toBe(false);
  expect(tester.firstRun).toBe(false);
  expect(tester.version).toBe("1.2.3-test.4");
});

test("VelopackApp should forward library logs to the logger callback", async () => {
  await tempd3(async (storeDir, rootDir, _) => {
    let messages: string[] = [];
    VelopackApp.build()
      .setLogger((_level, msg) => messages.push(msg))
      .setLocator(tempLocator(storeDir, rootDir))
      .run();

    await vi.waitFor(() => {
      expect(messages.some((msg) => msg.includes("VelopackApp: Running with args"))).toBe(true);
    });
  });
});
