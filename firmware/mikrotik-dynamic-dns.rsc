# MikroTik Dynamic DNS Sync Script
# Upload to router as dynamic-dns-sync.rsc and import:
#   /import file-name=dynamic-dns-sync.rsc
# Creates DNS entries (name + name.home.arpa) for every bound DHCP lease.
# Run via scheduler every 60s:
#   /system scheduler add name=dynamic-dns-sync interval=60s \
#     on-event="/import file-name=dynamic-dns-sync.rsc"

:local domain "home.arpa"

:foreach lease in=[/ip dhcp-server lease find where status=bound] do={
    :local host [/ip dhcp-server lease get $lease host-name]
    :local addr [/ip dhcp-server lease get $lease address]

    :if ([:len $host] > 0) do={
        :local fqdn ($host . "." . $domain)

        # Plain hostname (e.g. filament-lamp)
        :local existing [/ip dns static find where name=$host]
        :if ([:len $existing] = 0) do={
            /ip dns static add name=$host address=$addr type=A ttl=1d
        } else={
            :local old [/ip dns static get $existing address]
            :if ($old != $addr) do={
                /ip dns static set $existing address=$addr
            }
        }

        # FQDN (e.g. filament-lamp.home.arpa)
        :local existingFqdn [/ip dns static find where name=$fqdn]
        :if ([:len $existingFqdn] = 0) do={
            /ip dns static add name=$fqdn address=$addr type=A ttl=1d
        } else={
            :local oldFqdn [/ip dns static get $existingFqdn address]
            :if ($oldFqdn != $addr) do={
                /ip dns static set $existingFqdn address=$addr
            }
        }
    }
}
