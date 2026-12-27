![antidorm: bilgisayarını uyanık tutar](docs/assets/banner.png)

# antidorm

[![CI](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml/badge.svg)](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml)

Bilgisayarı istediğin süre boyunca uyanık tutan küçük bir komut satırı aracı: uzun bir indirme, derleme, video işleme ya da uzaktan bağlantı sırasında işe yarar. Süre dolunca normal uyku ayarların yeniden geçerli olur.

- Tek küçük dosya; yönetici hakkı istemez, sonradan geri alınacak bir ayar değiştirmez.
- Arka planda çalışır, terminal hemen boşa çıkar.
- Açıkken yaklaşık 1 MB özel bellek kullanır, ölçülebilir CPU kullanmaz (Windows 11'de ölçüldü).

![antidorm 2h, antidorm -d ve antidorm off komutlarının gerçek çıktısı](docs/assets/session.png)

> **Durum:** Windows 11 için yapıldı ve orada kullanılıyor. Linux ve macOS desteği **deneyseldir**: henüz gerçek bir bilgisayarda denenmedi. CI rozeti yalnızca otomatik derleme ve testleri gösterir.

[English README](README.md)

## Kurulum

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/ahseyg/antidorm/main/install.ps1 | iex
```

`%LOCALAPPDATA%\Programs\antidorm` klasörüne kurar ve kullanıcı `PATH` değişkenine ekler. Kurulumdan sonra yeni bir terminal aç.

**Linux x64 / macOS Apple Silicon (deneysel):**

```sh
curl -fsSL https://raw.githubusercontent.com/ahseyg/antidorm/main/install.sh | sh
```

`~/.local/bin` klasörüne kurar; bu klasör `PATH` içinde değilse eklemen gerekir.

**Kaynaktan, [Rust](https://rustup.rs) ile:**

```sh
cargo install --git https://github.com/ahseyg/antidorm
```

**Çalıştığını kontrol et:**

```sh
antidorm 1m
antidorm status    # "OS request: held" satırı, sistemin isteği kabul ettiğini gösterir
antidorm off
```

**Güncelleme:** `antidorm off` yaz, sonra kurulum komutunu yeniden çalıştır.

<details>
<summary>Kurulum betiği seçenekleri</summary>

İki betik de son sürümü indirir, `.sha256` özetini doğrular ve şu ortam değişkenlerini kabul eder:

- `ANTIDORM_FROM`: indirmek yerine kurulacak yerel dosyanın yolu.
- `ANTIDORM_INSTALL_DIR`: özel hedef klasör (`PATH` değiştirilmez).
- `ANTIDORM_REPO`: başka bir GitHub deposu (`sahip/depo`, varsayılan `ahseyg/antidorm`).

</details>

## Kullanım

```sh
antidorm                    # aç/kapat (aktifse durdurur, kapalıysa süresiz başlatır)
antidorm 2h                 # 2 saat uyanık tut (90m, 1h30m, 45, 1.5h, 30s, 2d)
antidorm on                 # `antidorm off` yazılana kadar uyanık tut
antidorm 45 -d              # 45 dakika boyunca ekranı da açık tut (yalın sayı = dakika)
antidorm --until 18:30      # yerel saat 18:30'a kadar uyanık tut
antidorm --pid 1234         # 1234 numaralı süreç bitene kadar (veya süre dolana kadar)
antidorm -d -- make build   # komut ön planda çalışırken uyanık tut, çıkış kodunu aynen döndür
antidorm status             # aktif durum, canlı OS isteği, güç kaynağı, son bekleme bilgisi
antidorm off                # aktif oturumu durdur
antidorm uninstall          # oturumu durdur, durum dosyalarını ve varsayılan kurulumu kaldır
```

- Seçenekler: `-d`/`--display` (ekranı açık tut), `-a`/`--away` (yalnızca Windows), `-q`/`--quiet`, `--until HH:MM`, `--pid N`.
- Aktif oturum varken ayar içeren komutlar oturumu kapatmadan günceller; yalnızca bayrak veren komutlar (`antidorm -d`) mevcut süreyi ve izlenen PID'yi korur. Yalnızca parametresiz `antidorm` ve `antidorm off` oturumu durdurur.
- Çıkış kodları: `0` başarılı, `1` çalışma zamanı hatası, `2` hatalı kullanım.

### Durum çıktısı

`antidorm status` kayıtlı bir dosyaya güvenmez, durumu işletim sistemine sorar:

```text
Status:        active
Mode:          system+display
Worker PID:    2752
OS request:    held (SystemRequired,ExecutionRequired,DisplayRequired; verified live)
Started:       2026-12-27 19:29:59
Elapsed:       1s
Remaining:     1h 59m 59s (until 2026-12-27 21:29:59)
Waited PID:    none
Power source:  AC (battery 79%)
Last standby:  2026-12-27 03:51:06 (none during this session; event 506: on Modern Standby this also fires when the screen turns off)
Warnings:
  - Lid close, power button, and manual sleep always take precedence over keep-awake requests.
  - Windows Modern Standby detected: if unplugged onto battery, the OS drops power requests after at most 5 minutes.
```

## Kaldırma

```sh
antidorm uninstall
```

Açık oturumu durdurur ve antidorm'un kendi durum dosyalarını siler. Varsayılan klasöre kurulduysa programı da kaldırır, Windows'ta `PATH` kaydını temizler. Başka bir yere kurulduysa (örneğin Cargo ile) dosyaya dokunmaz, yalnızca yolunu yazar.

## Kısıtlamalar

- Kapağı kapatma, güç tuşu ve elle uyku her zaman önceliklidir.
- **Windows Modern Standby (pilde):** İşletim sistemi güç isteklerini en fazla 5 dakika sonra düşürür; `--away` Modern Standby sistemlerde etkisizdir.
- **Linux:** `systemd-inhibit` (`systemd-logind`) gerekir. SSH ile bağlıyken veya oturum açık değilken sistem, normal kullanıcıya uyku kilidi vermeyebilir. `-d`/`--display` henüz desteklenmez.
- **Linux ve macOS:** Deneyseldir, henüz gerçek bir bilgisayarda denenmedi.
- **İndirilen dosyalar:** Kod imzası yoktur; `.exe` dosyasını tarayıcıdan indirirsen Windows SmartScreen uyarısı gösterebilir. Hazır dosyalar yalnızca Windows x64, Linux x64 ve macOS Apple Silicon içindir.

## Lisans

GPL-3.0-or-later ile lisanslanmıştır.
