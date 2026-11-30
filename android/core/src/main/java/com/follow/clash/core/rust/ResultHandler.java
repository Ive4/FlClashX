package com.follow.clash.core.rust;

@FunctionalInterface
public interface ResultHandler {
    void onResult(byte[] data);
}
