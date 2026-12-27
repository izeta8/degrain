# Degrain

Separa las fotos buenas de las malas y quita el grano a tandas enteras, sin IA y sin modificar los originales.

![Ventana principal: a la izquierda la foto con grano, a la derecha la foto limpia](docs/captura.png)

Es una herramienta de uso personal. La hice para limpiar sesiones enteras de una vez, en lugar de ir foto por foto.

## Qué hace

- **Entrada:** RAW de Sony (`.ARW`) y JPEG.
- **Salida:** DNG, TIFF de 16 bits o JPEG.
- **Ajustes:** grano, manchas de color, detalle y sombras, por foto o para toda la tanda.
- **Método:** BM3D. Promedia zonas parecidas de la propia foto, así que no inventa detalle.

En los RAW trabaja sobre los datos del sensor, antes del revelado. No corrige desenfoque, fotos movidas ni falta de luz.

## Seleccionar

1. Abre o arrastra la carpeta con los RAW y JPEG recién copiados.
2. Marca cada foto: <kbd>P</kbd> buena, <kbd>X</kbd> mala, <kbd>U</kbd> sin decidir. Las teclas están siempre a la vista abajo.
3. Pulsa **Separar**. Las buenas se abren en **Quitar grano**.

```
tu-carpeta/
├── onak/          buenas
│   ├── RAW/
│   ├── JPEG/
│   └── limpias/   copias sin grano
└── deskartiak/    malas
    ├── RAW/
    └── JPEG/
```

- El RAW y el JPEG con el mismo nombre cuentan como una foto. Los `.xmp` viajan con ella.
- Los archivos se mueven, no se copian. Nunca se borra ni se pisa una foto.
- Las que quedan sin decidir no se mueven.
- **Deshacer separación** devuelve todo a su sitio, también otro día.
- Lo marcado se guarda en `.degrain-seleccion.txt`, dentro de la carpeta.

Importa en Lightroom después de separar: si ya estaban en el catálogo, aparecerán como perdidas.

## Quitar grano

1. Arrastra fotos o una carpeta a la ventana.
2. Mueve la línea central para comparar el antes y el después.
3. Ajusta y pulsa **Aplicar a las marcadas** para copiarlo al resto.
4. Pulsa **Exportar**. Las copias van a la carpeta `limpias`, junto a las fotos.

Si una foto está en RAW y en JPEG con el mismo nombre, se usa el RAW.

<details>
<summary>Atajos de teclado</summary>

**Seleccionar**

| Tecla | Acción |
|---|---|
| <kbd>P</kbd> / <kbd>X</kbd> / <kbd>U</kbd> | Buena, mala o sin decidir, y pasa a la siguiente |
| <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd> | Moverse |
| <kbd>Espacio</kbd> | Ver en grande o volver al grid |
| <kbd>Z</kbd> | En grande, zoom al 100 % |
| <kbd>Ctrl</kbd> + rueda | Tamaño de las miniaturas |

**Quitar grano**

| Tecla | Acción |
|---|---|
| <kbd>←</kbd> <kbd>→</kbd> | Cambiar de foto |
| <kbd>Espacio</kbd> | Marcar o desmarcar |
| <kbd>Supr</kbd> | Quitar de la lista |
| <kbd>Ctrl</kbd> + <kbd>A</kbd> | Marcar todas |
| <kbd>Ctrl</kbd> + <kbd>+</kbd> / <kbd>−</kbd> / <kbd>0</kbd> | Acercar, alejar o ajustar a la ventana |

</details>

## Compilar

**Windows:** doble clic en `actualizar.cmd`. Compila, deja el programa en `dist\Degrain.exe` y crea el acceso en el menú Inicio. Sirve igual para la primera vez y para actualizar.

Hace falta [Rust](https://rustup.rs) con las herramientas de C++ de Visual Studio, que su instalador ofrece.

**Linux, o Windows desde Linux:** con Docker.

```sh
docker build -t degrain-build docker
./dev.sh cargo build --release                                   # Linux
./dev.sh cargo build --release --target x86_64-pc-windows-gnu    # Windows
```

Funciona en Windows y Linux, con un procesador con AVX2 (2013 o posterior).

---

Foto de la captura: [Hong Kong in night (noise version)](https://commons.wikimedia.org/wiki/File:Hong_Kong_in_night_%28noise_version%29.jpg), Wikimedia Commons, CC0.
