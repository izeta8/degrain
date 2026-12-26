# Degrain

Quita el grano a tandas de fotos hechas con ISO alto, sin IA y sin tocar los originales.

![Ventana principal: a la izquierda la foto con grano, a la derecha la foto limpia](docs/captura.png)

Es una herramienta de uso personal. La hice para limpiar sesiones enteras de una vez, en lugar de ir foto por foto.

## Qué hace

- **Entrada:** RAW de Sony (`.ARW`) y JPEG.
- **Salida:** DNG, TIFF de 16 bits o JPEG.
- **Ajustes:** grano, manchas de color, detalle y sombras, por foto o para toda la tanda.
- **Método:** BM3D. Promedia zonas parecidas de la propia foto, así que no inventa detalle.

En los RAW trabaja sobre los datos del sensor, antes del revelado. No corrige desenfoque, fotos movidas ni falta de luz.

## Uso

1. Arrastra fotos o una carpeta a la ventana.
2. Mueve la línea central para comparar el antes y el después.
3. Ajusta y pulsa **Aplicar a las marcadas** para copiarlo al resto.
4. Pulsa **Exportar**. Las copias van a la carpeta `limpias`, junto a las fotos.

Si una foto está en RAW y en JPEG con el mismo nombre, se usa el RAW.

<details>
<summary>Atajos de teclado</summary>

| Tecla | Acción |
|---|---|
| <kbd>←</kbd> <kbd>→</kbd> | Cambiar de foto |
| <kbd>Espacio</kbd> | Marcar o desmarcar |
| <kbd>Supr</kbd> | Quitar de la lista |
| <kbd>Ctrl</kbd> + <kbd>A</kbd> | Marcar todas |
| <kbd>Ctrl</kbd> + <kbd>+</kbd> / <kbd>−</kbd> / <kbd>0</kbd> | Acercar, alejar o ajustar a la ventana |

</details>

## Compilar

Escrito en Rust. Solo hace falta Docker:

```sh
docker build -t degrain-build docker
./dev.sh cargo build --release                                   # Linux
./dev.sh cargo build --release --target x86_64-pc-windows-gnu    # Windows
```

Funciona en Windows y Linux, con un procesador con AVX2 (2013 o posterior).

---

Foto de la captura: [Hong Kong in night (noise version)](https://commons.wikimedia.org/wiki/File:Hong_Kong_in_night_%28noise_version%29.jpg), Wikimedia Commons, CC0.
