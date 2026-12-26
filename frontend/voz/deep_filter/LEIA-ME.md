# DeepFilterNet, só o que roda o modelo

Cópia de `libDF` do [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) (MIT ou Apache-2.0, código e pesos), revisão
`7b14b895fe7fc42cab72b4a4c1e49c982bd6404b`. O modelo é o `models/DeepFilterNet3_onnx.tar.gz` da mesma revisão, em
`frontend/web/src/features/chamadas/voz/modelo.bin`.

Está aqui, e não como dependência, porque a original só compila com o tract até a 0.21.5, que não usa SIMD em WebAssembly:
com a 0.21.6 cada quadro custa 42% menos, com o mesmo resultado. O que mudou em `src/tract.rs`:

- `symbol_table` virou `symbols`;
- `otimizar` dá nomes únicos aos nós antes de otimizar o modelo, senão o tract 0.21.6 falha com "duplicate name".

O `Cargo.toml` perdeu os recursos que o relay não usa (treino, HDF5, linha de comando).
