import { NativeAbility, WebHost } from '@ohos-rs/ability';
import { AbilityConstant, Want, wantAgent } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { backgroundTaskManager } from '@kit.BackgroundTasksKit';
import { fileIo, picker } from '@kit.CoreFileKit';
import { window } from '@kit.ArkUI';
import native from 'libgproxy_app.so';
import type { Tray } from './Tray';

/** Closes a dialog or goes back in the console. The first page leaves the application. */
const BACK = `(() => {
  const dialog = [...document.querySelectorAll('dialog[open]')].pop();
  if (dialog) { dialog.dispatchEvent(new Event('cancel', { cancelable: true })); return true; }
  if (window.navigation?.canGoBack) { history.back(); return true; }
  return false;
})()`;

interface SavedFile {
  name: string;
  text: string;
}

export default class EntryAbility extends NativeAbility {
  public moduleName: string = 'gproxy_app';
  public defaultPage: boolean = true;
  public mode: 'xcomponent' | 'webview' = 'webview';
  private tray: Tray | undefined;
  private hidden: boolean = false;
  private mainWindow: window.Window | undefined;

  async onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): Promise<void> {
    this.hidden = launchParam.launchReason === AbilityConstant.LaunchReason.AUTO_STARTUP;
    native.listen((event: string, text: string) => {
      this.receive(event, text).catch((error: Error) => console.error(`gproxy ${event}: ${error.message}`));
    });
    WebHost.configureBackNavigation(BACK, () => {
      this.context.moveAbilityToBackground().catch((error: Error) => console.error(error.message));
    });
    await super.onCreate(want, launchParam);
  }

  async onWindowStageCreate(windowStage: window.WindowStage): Promise<void> {
    this.mainWindow = windowStage.getMainWindowSync();
    await this.mainWindow.setWindowLayoutFullScreen(false);
    if (this.isComputer()) {
      this.mainWindow.on('windowWillClose', async (): Promise<boolean> => {
        if (!this.tray?.ready) return false;
        await this.context.hideAbility();
        return true;
      });
    }
    await super.onWindowStageCreate(windowStage);
  }

  onNewWant(_want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.hidden = false;
  }

  async onDestroy(): Promise<void> {
    this.tray?.remove();
    try {
      await super.onDestroy();
    } finally {
      native.stop();
    }
  }

  private isComputer(): boolean {
    return deviceInfo.deviceType === '2in1' || deviceInfo.deviceType === 'pc';
  }

  private async receive(event: string, text: string): Promise<void> {
    if (event === 'save') {
      await this.save(JSON.parse(text) as SavedFile);
    } else if (event === 'failed') {
      this.mainWindow?.getUIContext().showAlertDialog({
        title: $r('app.string.failed'),
        message: text,
        cancel: () => { this.context.terminateSelf(); },
      });
    } else {
      await this.keepRunning().catch((error: Error) => console.error(`gproxy in the background: ${error.message}`));
      if (this.isComputer() && canIUse('SystemCapability.PCService.StatusBarManager')) {
        const module = await import('./Tray');
        this.tray = new module.Tray(this.context);
        await this.tray.install(text);
        if (this.hidden) await this.context.hideAbility();
      }
    }
  }

  /** The system stops the network of an application in the background otherwise. */
  private async keepRunning(): Promise<void> {
    const agent = await wantAgent.getWantAgent({
      wants: [{ bundleName: this.context.applicationInfo.name, abilityName: this.context.abilityInfo.name }],
      actionType: wantAgent.OperationType.START_ABILITY,
      requestCode: 0,
      actionFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG],
    });
    const mode = backgroundTaskManager.BackgroundMode.TASK_KEEPING;
    await backgroundTaskManager.startBackgroundRunning(this.context, mode, agent);
  }

  private async save(saved: SavedFile): Promise<void> {
    const options = new picker.DocumentSaveOptions();
    options.newFileNames = [saved.name];
    const targets = await new picker.DocumentViewPicker(this.context).save(options);
    if (targets.length === 0) return;
    const mode = fileIo.OpenMode.READ_WRITE | fileIo.OpenMode.CREATE | fileIo.OpenMode.TRUNC;
    const file = await fileIo.open(targets[0], mode);
    try {
      await fileIo.write(file.fd, saved.text);
    } finally {
      await fileIo.close(file);
    }
  }
}
