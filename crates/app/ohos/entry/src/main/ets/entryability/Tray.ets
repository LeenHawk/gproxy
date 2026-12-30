import { common, Want } from '@kit.AbilityKit';
import { emitter } from '@kit.BasicServicesKit';
import { statusBarManager } from '@kit.DeskTopExtensionKit';
import { image } from '@kit.ImageKit';

/** The icon in the status bar of a computer. */
export class Tray {
  public ready: boolean = false;
  private context: common.UIAbilityContext;

  constructor(context: common.UIAbilityContext) {
    this.context = context;
  }

  async install(address: string): Promise<void> {
    const file = this.context.resourceManager.getRawFileContentSync('icon.png');
    const source = image.createImageSource(file.buffer);
    const icon = await source.createPixelMap({ desiredSize: { width: 24, height: 24 } });
    await source.release();
    const text = (name: string): string => this.context.resourceManager.getStringByNameSync(name);
    const ability = this.context.abilityInfo.name;
    statusBarManager.on('statusBarIconClick', (): void => this.open());
    statusBarManager.on('rightMenuClick', (event: emitter.EventData): void => this.select(event.data?.['menuCode']));
    statusBarManager.addToStatusBar(this.context, {
      icons: { white: icon, black: icon },
      quickOperation: { title: 'GPROXY', height: 1, abilityName: '' },
      statusBarGroupMenu: [[
        { title: `GPROXY - ${address}`, menuAction: { abilityName: ability } },
        { title: text('open'), menuAction: { abilityName: ability } },
        { title: text('login'), menuAction: { abilityName: ability, notifyOnly: true, menuCode: 'login' } },
        { title: text('quit'), menuAction: { abilityName: ability, notifyOnly: true, menuCode: 'quit' } },
      ]],
    });
    this.ready = true;
  }

  private select(code: string | undefined): void {
    if (code === 'quit') {
      this.context.terminateSelf().catch((error: Error) => console.error(error.message));
    } else if (code === 'login') {
      // Only the user can allow the start, on this page of the settings.
      this.start({
        bundleName: 'com.huawei.hmos.settings',
        abilityName: 'com.huawei.hmos.settings.MainAbility',
        uri: 'pc_app_setup_settings',
      });
    } else {
      this.open();
    }
  }

  private open(): void {
    this.start({
      bundleName: this.context.applicationInfo.name,
      abilityName: this.context.abilityInfo.name,
    });
  }

  private start(want: Want): void {
    this.context.startAbility(want).catch((error: Error) => console.error(error.message));
  }

  remove(): void {
    if (this.ready) statusBarManager.removeFromStatusBar(this.context);
    this.ready = false;
  }
}
