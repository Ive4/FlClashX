import { VpnExtensionAbility, vpnExtension } from '@kit.NetworkKit';
import { Want } from '@kit.AbilityKit';
import bridge from 'libflclash_vpn.so';
import { fileIo } from '@kit.CoreFileKit';
import { CoreRequest, VpnCommand, VpnRequest, writeVpnState } from './VpnState';
import ConnectionOwners from './ConnectionOwners';
import DiagnosticLog from './DiagnosticLog';

export default class FlClashVpnAbility extends VpnExtensionAbility {
  private connection?: vpnExtension.VpnConnection;
  private timer: number = -1;
  private destroyed: boolean = false;
  private shutdownRequested: boolean = false;
  private status: string = '';
  private stage: string = 'initializing';
  private control: string = '';
  private processing: boolean = false;
  private lastCommand: string = '';
  private hasInterface: boolean = false;
  private owners?: ConnectionOwners;
  private diagnostics?: DiagnosticLog;
  private environment: number = -1;

  onCreate(want: Want): void {
    const request = JSON.parse(want.parameters?.core as string) as CoreRequest;
    this.control = request.control;
    this.diagnostics = new DiagnosticLog(this.context.filesDir, 'vpn');
    this.diagnostics.beginSession(this.control);
    this.diagnostics.watchSystemEvents();
    this.diagnostics.startSampling();
    this.environment = this.context.getApplicationContext().on('environment', {
      onConfigurationUpdated: (): void => {},
      onMemoryLevel: (level: number): void => {
        this.diagnostics?.record('vpn_memory_pressure', `level=${level}`);
        this.diagnostics?.sample('memory_pressure');
        bridge.trimMemory();
      }
    });
    this.owners = new ConnectionOwners(`${this.context.filesDir}/vpn-applications.json`);
    this.run(request).catch((error: Error) => {
      if (this.destroyed) return;
      console.error(`FlClash Core: ${error.message}`);
      this.diagnostics?.record('core_failed', error.message);
      this.diagnostics?.state('core_failed', false);
      writeVpnState(`${this.control}.core`, `error:${error.message}`);
      this.stopExtension();
    });
  }

  private async run(request: CoreRequest): Promise<void> {
    this.connection = vpnExtension.createVpnConnection(this.context);
    await this.connection.protectProcessNet();
    if (this.destroyed) return;
    const operation = bridge.runCore(request.endpoint, request.engine);
    writeVpnState(`${this.control}.core`, 'ready');
    this.diagnostics?.state('core_ready', true);
    this.timer = setInterval(() => {
      this.consume().catch((error: Error) => console.error(error.message));
      this.owners?.poll().catch((error: Error) => console.error(error.message));
    }, 100);
    try {
      await operation;
    } finally {
      if (this.timer !== -1) { clearInterval(this.timer); this.timer = -1; }
      if (!this.destroyed) await this.stopTunnel();
    }
    if (this.destroyed) return;
    this.diagnostics?.state('core_returned', false);
    writeVpnState(`${this.control}.core`, 'stopped');
    if (!this.shutdownRequested) await this.stopExtension();
  }

  private async stopExtension(): Promise<void> {
    if (this.destroyed) return;
    await vpnExtension.stopVpnExtensionAbility({ bundleName: 'com.follow.fl_clash', abilityName: 'FlClashVpnAbility' });
  }

  private async consume(): Promise<void> {
    if (this.processing || this.destroyed || !fileIo.accessSync(this.control)) return;
    const text = fileIo.readTextSync(this.control);
    if (text === this.lastCommand) return;
    this.lastCommand = text;
    this.processing = true;
    const command = JSON.parse(text) as VpnCommand;
    if (command.action === 'shutdown') {
      this.shutdownRequested = true;
      bridge.stopCore();
      return;
    }
    if (command.action === 'lightweight') {
      try {
        await bridge.enterLightweight(JSON.stringify({
          runningSince: command.runningSince, tunnelStatus: command.tunnelStatus
        }));
        writeVpnState(command.status, 'ready');
      } catch (error) {
        writeVpnState(command.status, `error:${(error as Error).message}`);
      } finally {
        this.processing = false;
      }
      return;
    }
    this.status = command.status;
    this.diagnostics?.record(`command_${command.action}`);
    try {
      await this.stopTunnel();
      if (command.action === 'start' && command.request) await this.start(command.request);
      else writeVpnState(this.status, 'stopped');
    } catch (error) {
      await this.stopTunnel();
      const message = (error as Error).message;
      this.diagnostics?.record('tunnel_failed', `stage=${this.stage} ${message}`);
      console.error(`FlClash VPN ${this.stage}: ${message}`);
      writeVpnState(this.status, `error:${this.stage}: ${message}`);
    } finally {
      this.processing = false;
    }
  }

  private async start(request: VpnRequest): Promise<void> {
    const addresses: vpnExtension.LinkAddress[] = [
      { address: { address: '172.19.0.1', family: 1 }, prefixLength: 30 }
    ];
    if (request.ipv6) addresses.push({ address: { address: 'fdfe:dcba:9876::1', family: 2 }, prefixLength: 126 });
    const routeAddresses = Array.from(new Set([
      ...request.routes,
      '172.19.0.2/32'
    ]));
    const routes: vpnExtension.RouteInfo[] = [];
    const appliedRoutes: string[] = [];
    for (const cidr of routeAddresses) {
      const parts = cidr.split('/');
      const ipv6 = parts[0].includes(':');
      if (ipv6 && !request.ipv6) continue;
      appliedRoutes.push(cidr);
      routes.push({
        interface: 'vpn-tun', destination: { address: { address: parts[0], family: ipv6 ? 2 : 1 }, prefixLength: Number(parts[1]) },
        gateway: { address: ipv6 ? '::' : '0.0.0.0', family: ipv6 ? 2 : 1 }, hasGateway: false,
        isDefaultRoute: parts[1] === '0'
      });
    }
    const config: vpnExtension.VpnConfig = {
      addresses, routes, dnsAddresses: ['172.19.0.2'], mtu: request.mtu,
      isIPv4Accepted: true, isIPv6Accepted: request.ipv6, isBlocking: false
    };
    if (request.accepted.length > 0) config.trustedApplications = request.accepted;
    else config.blockedApplications = request.blocked;
    if (!this.connection) throw new Error('VPN extension has stopped');
    this.stage = 'create virtual interface';
    await this.connection.protectProcessNet();
    const fd = await this.connection.create(config);
    this.hasInterface = true;
    if (this.destroyed) { await this.connection.destroy(); return; }
    this.stage = 'attach Core';
    await bridge.startTun(fd, JSON.stringify({
      stack: request.stack,
      address: request.ipv6 ? '172.19.0.1/30,fdfe:dcba:9876::1/126' : '172.19.0.1/30',
      dns: request.dnsHijacking ? '0.0.0.0,::' : '172.19.0.2', mtu: request.mtu,
      routes: appliedRoutes, ipv6: request.ipv6
    }));
    if (this.destroyed) { await bridge.stopTun(); return; }
    writeVpnState(this.status, 'ready');
    this.diagnostics?.state('tunnel_ready', true);
    this.diagnostics?.sample('tunnel_ready');
  }

  private async stopTunnel(): Promise<void> {
    await bridge.stopTun();
    if (this.connection && this.hasInterface) {
      await this.connection.destroy();
      this.hasInterface = false;
      this.diagnostics?.record('tunnel_stopped');
    }
  }

  onDestroy(): void {
    this.destroyed = true;
    this.diagnostics?.state('extension_destroyed', false);
    this.diagnostics?.close();
    if (this.environment !== -1) {
      this.context.getApplicationContext().off('environment', this.environment)
        .catch(() => console.warn('FlClash memory observer cleanup failed'));
      this.environment = -1;
    }
    if (this.timer !== -1) { clearInterval(this.timer); this.timer = -1; }
    bridge.stopCore();
    writeVpnState(`${this.control}.core`, 'stopped');
    if (this.status) writeVpnState(this.status, 'stopped');
    this.stopTunnel().catch((error: Error) => console.error(`VPN teardown: ${error.message}`));
  }
}
