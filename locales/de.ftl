# Shared titles
title-update = { $app_title } Update
title-setup = { $app_title } Setup
title-uninstall = Deinstallation von { $app_title }
error-title = Fehler in { $program_name }

# Shared buttons
btn-cancel = Abbrechen
btn-install-update = Update installieren
btn-install = Installieren
btn-update = Aktualisieren
btn-downgrade = Downgrade
btn-repair = Reparieren
btn-open-log = Protokoll öffnen
btn-open-install-dir = Installationsverzeichnis öffnen
btn-ok = OK
# Elevation (dialogs_common.rs)
elevate-header = Administratorberechtigung erforderlich
elevate-body = { $app_title } benötigt Administratorberechtigungen, um Version { $app_version } zu installieren. Möchten Sie das Update fortsetzen?

# Restart required (prerequisite.rs)
restart-header = Neustart erforderlich
restart-body = Ihr Computer muss neu gestartet werden, bevor das Setup fortgesetzt werden kann. Bitte starten Sie den Computer neu und führen Sie das Setup erneut aus.

# Missing dependencies (prerequisite.rs)
missing-deps-header = Zusätzliche Komponenten erforderlich
missing-deps-body = { $app_title } benötigt zunächst die Installation folgender Komponenten: { $deps }. Möchten Sie diese jetzt herunterladen und installieren?

# Uninstall with errors (uninstall)
uninstall-errors-header = Deinstallation mit Problemen abgeschlossen
uninstall-errors-body = { $app_title } wurde deinstalliert, aber einige Dateien oder Ordner konnten nicht entfernt werden. Sie können sie manuell löschen oder die Anwendung erneut installieren und die Deinstallation wiederholen.
uninstall-errors-log = Details wurden gespeichert unter: { $path }

# Overwrite/repair dialog (install.rs)
overwrite-already-installed = { $app_title } ist bereits installiert
overwrite-repair-body = Diese Anwendung ist bereits auf Ihrem Computer installiert. Falls sie nicht korrekt funktioniert, können Sie versuchen, sie durch eine Neuinstallation zu reparieren.
overwrite-older-installed = { $app_title } ist bereits installiert
overwrite-update-body = Version { $old_version } ist derzeit installiert. Möchten Sie auf Version { $app_version } aktualisieren?
overwrite-newer-installed = Eine neuere Version von { $app_title } ist bereits installiert
overwrite-downgrade-body = Version { $old_version } ist derzeit installiert und ist neuer als dieser Installer. Ein Downgrade wird nicht empfohlen und kann zu Problemen führen. Möchten Sie trotzdem fortfahren?
overwrite-footer = Installiert unter: { $path }

# Uninstall complete (uninstall.rs)
uninstall-header = Deinstallation abgeschlossen
uninstall-body = Die Anwendung wurde erfolgreich von Ihrem Computer entfernt.

# Uninstall progress (uninstall.rs)
uninstall-progress-header = { $app_title } wird deinstalliert
uninstall-progress-body = Dateien und Verknüpfungen werden entfernt, bitte warten...

# Install hook failed (install.rs)
install-hook-header = Installation teilweise erfolgreich
install-hook-body = Die Installation wurde abgeschlossen, aber einige Schritte sind möglicherweise fehlgeschlagen. Falls die Anwendung nicht korrekt funktioniert, können Sie sie erneut installieren oder den Anwendungsautor kontaktieren.

# Splash fallback (splash.rs)
splash-header = { $app_title } wird installiert
splash-body = { $app_title } { $app_version } wird eingerichtet, bitte warten...

# Dependency download (prerequisite.rs)
deps-download-header = Erforderliche Komponente wird heruntergeladen
deps-download-body = { $dep_name } wird heruntergeladen, bitte warten...

# Apply progress (apply_*_impl.rs)
apply-header = Update wird installiert
apply-body = Aktualisierung auf Version { $app_version }, bitte warten...

# Start error (start_windows_impl.rs)
start-corrupt-header = Installation beschädigt
start-corrupt-body = Diese Anwendung kann nicht gestartet werden, da einige ihrer Dateien fehlen oder beschädigt sind. Bitte installieren Sie die Anwendung erneut, um dies zu beheben.

# Generic error
error-header = Ein Fehler ist aufgetreten

# Setup error (wix msi)
setup-error-header = Setup konnte nicht fortgesetzt werden
setup-disk-space-insufficient = { $app_title } benötigt mindestens { $required_space } Speicherplatz für die Installation. Es sind nur { $available_space } verfügbar.
setup-windows-version-unsupported = Dieser Installer erfordert Windows 7 SP1 oder höher und kann nicht ausgeführt werden.
setup-embedded-zip-missing = Die eingebettete Zip-Datei konnte nicht gefunden werden. Bitte kontaktieren Sie den Anwendungsautor.
setup-os-version-required = Diese Anwendung erfordert Windows { $os_version } oder höher.
setup-cpu-arch-unsupported = Diese Anwendung ({ $machine_arch }) unterstützt Ihre CPU-Architektur nicht.
setup-stop-app-failed = Die Anwendung konnte nicht beendet werden ({ $error }). Bitte schließen Sie die Anwendung und führen Sie den Installer erneut aus.
setup-remove-dir-failed = Das vorhandene Anwendungsverzeichnis konnte nicht entfernt werden. Bitte schließen Sie die Anwendung und führen Sie den Installer erneut aus. Falls das Problem weiterhin besteht, versuchen Sie zuerst eine Deinstallation über "Programme und Features" oder starten Sie den Computer neu.
setup-update-exe-missing = Diesem Installer fehlt eine kritische Binärdatei (Update.exe). Bitte kontaktieren Sie den Anwendungsautor.
setup-main-exe-missing = Die ausführbare Hauptdatei wurde im Paket nicht gefunden. Bitte kontaktieren Sie den Anwendungsautor.

# MSI Installer UI - Common
msi-dlg-title = { $app_title } Setup
msi-btn-back = &Zurück
msi-btn-next = &Weiter
msi-btn-cancel = Abbrechen
msi-btn-finish = &Fertig stellen
msi-btn-ok = OK
msi-btn-yes = &Ja
msi-btn-no = &Nein
msi-btn-retry = &Wiederholen
msi-btn-ignore = &Ignorieren

# MSI Installer UI - Welcome Dialog
msi-welcome-title = Willkommen beim Setup-Assistenten für { $app_title }
msi-welcome-description = Der Setup-Assistent installiert { $app_title } auf Ihrem Computer. Klicken Sie auf "Weiter", um fortzufahren, oder auf "Abbrechen", um den Setup-Assistenten zu beenden.
msi-welcome-update-description = Der Setup-Assistent aktualisiert { $app_title } auf Ihrem Computer. Klicken Sie auf "Weiter", um fortzufahren, oder auf "Abbrechen", um den Setup-Assistenten zu beenden.

# MSI Installer UI - Exit Dialog
msi-exit-title = Der Setup-Assistent für { $app_title } wurde abgeschlossen
msi-exit-description = Klicken Sie auf "Fertig stellen", um den Setup-Assistenten zu beenden.
msi-exit-launch-checkbox = { $app_title } starten

# MSI Installer UI - Prepare Dialog
msi-prepare-title = Willkommen beim Setup-Assistenten für { $app_title }
msi-prepare-description = Bitte warten Sie, während der Setup-Assistent die Installation vorbereitet.

# MSI Installer UI - License Agreement Dialog
msi-license-title = Endbenutzer-Lizenzvereinbarung
msi-license-description = Bitte lesen Sie die folgende Lizenzvereinbarung sorgfältig durch.
msi-license-checkbox = Ich &stimme den Bedingungen der Lizenzvereinbarung zu

# MSI Installer UI - Install Scope Dialog
msi-scope-title = Installationsumfang
msi-scope-description = Wählen Sie den Installationsumfang.
msi-scope-per-user = Nur für &Sie installieren
msi-scope-per-machine = Für &alle Benutzer installieren
msi-scope-per-user-description = Installation nur für den aktuellen Benutzer
msi-scope-no-per-user-description = Erfordert Administratorberechtigungen
msi-scope-per-machine-description = Erfordert Administratorberechtigungen

# MSI Installer UI - Verify Ready Dialog
msi-ready-install-title = Bereit zur Installation von { $app_title }
msi-ready-install-text = Klicken Sie auf "Installieren", um die Installation zu starten. Klicken Sie auf "Zurück", um Ihre Installationseinstellungen zu überprüfen oder zu ändern.
msi-ready-change-title = Bereit zur Änderung von { $app_title }
msi-ready-change-text = Klicken Sie auf "Ändern", um die Änderung der Installation zu starten. Klicken Sie auf "Zurück", um Ihre Installationseinstellungen zu überprüfen oder zu ändern.
msi-ready-repair-title = Bereit zur Reparatur von { $app_title }
msi-ready-repair-text = Klicken Sie auf "Reparieren", um die Reparatur zu starten. Klicken Sie auf "Zurück", um Ihre Installationseinstellungen zu überprüfen oder zu ändern.
msi-ready-remove-title = Bereit zum Entfernen von { $app_title }
msi-ready-remove-text = Klicken Sie auf "Entfernen", um { $app_title } von Ihrem Computer zu entfernen. Klicken Sie auf "Zurück", um Ihre Installationseinstellungen zu überprüfen oder zu ändern.
msi-ready-update-title = Bereit zum Aktualisieren von { $app_title }
msi-ready-update-text = Klicken Sie auf "Aktualisieren", um das Update zu starten. Klicken Sie auf "Zurück", um Ihre Installationseinstellungen zu überprüfen oder zu ändern.
msi-ready-btn-install = &Installieren
msi-ready-btn-change = &Ändern
msi-ready-btn-repair = Re&parieren
msi-ready-btn-remove = &Entfernen
msi-ready-btn-update = &Aktualisieren

# MSI Installer UI - Progress Dialog
msi-progress-installing-title = { $app_title } wird installiert
msi-progress-installing-text = Bitte warten Sie, während der Setup-Assistent { $app_title } installiert.
msi-progress-changing-title = { $app_title } wird geändert
msi-progress-changing-text = Bitte warten Sie, während der Setup-Assistent { $app_title } ändert.
msi-progress-repairing-title = { $app_title } wird repariert
msi-progress-repairing-text = Bitte warten Sie, während der Setup-Assistent { $app_title } repariert.
msi-progress-removing-title = { $app_title } wird entfernt
msi-progress-removing-text = Bitte warten Sie, während der Setup-Assistent { $app_title } entfernt.
msi-progress-updating-title = { $app_title } wird aktualisiert
msi-progress-updating-text = Bitte warten Sie, während der Setup-Assistent { $app_title } aktualisiert.
msi-progress-status = Status:

# MSI Installer UI - Maintenance Welcome Dialog
msi-maint-welcome-title = Willkommen beim Setup-Assistenten für { $app_title }
msi-maint-welcome-description = Der Setup-Assistent ermöglicht es Ihnen, { $app_title } zu reparieren oder zu entfernen. Klicken Sie auf "Weiter", um fortzufahren, oder auf "Abbrechen", um den Setup-Assistenten zu beenden.

# MSI Installer UI - Maintenance Type Dialog
msi-maint-type-title = Ändern, Reparieren oder Entfernen der Installation
msi-maint-type-description = Wählen Sie den gewünschten Vorgang aus.
msi-maint-change-button = &Ändern...
msi-maint-change-text = Ermöglicht Benutzern, die Auswahl der installierten Programmfunktionen sowie einzelne Funktionen zu ändern.
msi-maint-change-disabled = Ändern ist derzeit deaktiviert.
msi-maint-repair-button = Re&parieren
msi-maint-repair-text = Behebt Fehler der letzten Installation – ersetzt fehlende oder beschädigte Dateien, Verknüpfungen und Registrierungseinträge.
msi-maint-repair-disabled = Reparieren ist derzeit deaktiviert.
msi-maint-remove-button = &Entfernen
msi-maint-remove-text = Entfernt { $app_title } von Ihrem Computer.
msi-maint-remove-disabled = Entfernen ist derzeit deaktiviert.

# MSI Installer UI - Cancel Dialog
msi-cancel-text = Möchten Sie die Installation von { $app_title } wirklich abbrechen?

# MSI Installer UI - Browse Dialog
msi-browse-title = Aktuellen Zielordner ändern
msi-browse-description = Suchen Sie den Zielordner.
msi-browse-combo-label = &Suchen in:
msi-browse-path-label = &Ordnername:

# MSI Installer UI - Invalid Directory Dialog
msi-invalid-dir-text = Das angegebene Zielverzeichnis ist entweder ungültig oder befindet sich auf einem nicht unterstützten Laufwerkstyp.

# MSI Installer UI - Disk Cost Dialog
msi-disk-cost-title = Speicherplatzbedarf
msi-disk-cost-description = Der für die Installation der ausgewählten Funktionen erforderliche Speicherplatz.
msi-disk-cost-text = Die hervorgehobenen Volumes verfügen nicht über genügend Speicherplatz für die aktuell ausgewählten Funktionen. Sie können entweder einige Dateien von den hervorgehobenen Volumes entfernen, weniger Funktionen auf den lokalen Laufwerken installieren oder andere Ziellaufwerke auswählen.

# MSI Installer UI - Error Dialog
msi-error-dlg-title = Installationsinformationen für { $app_title }

# MSI Installer UI - Fatal Error Dialog
msi-fatal-title = Der Setup-Assistent für { $app_title } wurde vorzeitig beendet
msi-fatal-description1 = Das Setup von { $app_title } wurde unterbrochen. Ihr System wurde nicht verändert. Um dieses Programm zu einem späteren Zeitpunkt zu installieren, führen Sie das Setup bitte erneut aus.
msi-fatal-description2 = Klicken Sie auf "Fertig stellen", um den Setup-Assistenten zu beenden.

# MSI Installer UI - User Exit Dialog
msi-user-exit-title = Der Setup-Assistent für { $app_title } wurde unterbrochen
msi-user-exit-description1 = Das Setup von { $app_title } wurde unterbrochen. Ihr System wurde nicht verändert. Um dieses Programm zu einem späteren Zeitpunkt zu installieren, führen Sie das Setup bitte erneut aus.
msi-user-exit-description2 = Klicken Sie auf "Fertig stellen", um den Setup-Assistenten zu beenden.

# MSI Installer UI - Files In Use Dialog
msi-files-in-use-title = Dateien werden verwendet
msi-files-in-use-description = Einige Dateien, die aktualisiert werden müssen, werden zurzeit verwendet.
msi-files-in-use-text = Folgende Anwendungen verwenden Dateien, die von diesem Setup aktualisiert werden müssen. Schließen Sie diese Anwendungen und klicken Sie dann auf "Wiederholen", um die Installation fortzusetzen, oder auf "Beenden", um sie abzubrechen.
msi-files-in-use-exit = Be&enden

# MSI Installer UI - Restart Manager Files In Use Dialog
msi-rm-files-in-use-title = Dateien werden verwendet
msi-rm-files-in-use-description = Einige Dateien, die aktualisiert werden müssen, werden zurzeit verwendet.
msi-rm-files-in-use-text = Folgende Anwendungen verwenden Dateien, die von diesem Setup aktualisiert werden müssen. Der Setup-Assistent kann diese Anwendungen automatisch schließen und versuchen, sie neu zu starten. Alternativ können Sie sie manuell schließen und auf "OK" klicken, um die Installation fortzusetzen.
msi-rm-files-in-use-use-rm = Anwendungen automatisch &schließen und versuchen, sie nach Abschluss des Setups neu zu starten.
msi-rm-files-in-use-dont-use-rm = Anwendungen &nicht schließen. (Ein Neustart wird erforderlich sein.)

# MSI Installer UI - Resume Dialog
msi-resume-title = Der Setup-Assistent für { $app_title } wird fortgesetzt
msi-resume-description = Der Setup-Assistent wird die Installation von { $app_title } auf Ihrem Computer abschließen. Klicken Sie auf "Installieren", um fortzufahren, oder auf "Abbrechen", um den Setup-Assistenten zu beenden.
msi-resume-btn-install = &Installieren

# MSI Installer UI - Readme Dialog
msi-readme-title = Wichtige Informationen
msi-readme-description = Bitte lesen Sie die folgenden Informationen, bevor Sie fortfahren.

# MSI Installer UI - Downgrade Error
msi-downgrade-error = Eine neuere Version von { $app_title } ist bereits installiert.
