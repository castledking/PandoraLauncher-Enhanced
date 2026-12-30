package com.moulberry.pandora;

import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.Scanner;
import java.util.List;
import java.util.ArrayList;

public class LaunchWrapper {
    public static void main(String[] args) throws Throwable {
        Scanner scanner = new Scanner(System.in);
        List<String> arguments = new ArrayList<>();
        LegacyUrls legacyUrls = new LegacyUrls();
        while (true) {
            String command = scanner.nextLine();

            if (command.equals("exit")) {
                return;
            }

            String value = scanner.nextLine();

            if (command.equals("arg")) {
                arguments.add(value);
            } else if (command.equals("property")) {
                String propertyValue = scanner.nextLine();
                System.setProperty(value, propertyValue);
            } else if (command.equals("printproperty")) {
                System.out.println(System.getProperty(value));
            } else if (command.equals("legacy")) {
                legacyUrls.enable(value);
            } else if (command.equals("offlineSkin")) {
                String name = new String(Base64.getDecoder().decode(value), StandardCharsets.UTF_8);
                boolean slim = scanner.nextLine().equals("slim");
                byte[] png = Base64.getDecoder().decode(scanner.nextLine());
                legacyUrls.offlineSkin(name, png, slim);
            } else if (command.equals("launch")) {
                legacyUrls.install(value);
                String[] argumentsArray = arguments.toArray(new String[0]);
                Class.forName(value).getDeclaredMethod("main", String[].class).invoke(null, (Object) argumentsArray);
                return;
            }
        }
    }
}
